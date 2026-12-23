//! Local-UI HTTP routes for GOAT cloud account auth and early-access redemption (`#264` / Lane B2).
//!
//! All routes mount behind the host's `http_guard::middleware` (`Host`, `Origin`, `Sec-Fetch-Site`)
//! AND verify the local `ui_token` Bearer credential in constant time before reading request bodies.
//! Raw JWTs / entitlement tokens / assertions are NEVER returned to the browser.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};

use crate::http_guard::HttpGuard;

#[path = "account_login_http.rs"]
mod login_http;
#[path = "account_manage_http.rs"]
mod manage;
#[path = "account_oauth_handoff.rs"]
mod oauth_handoff;
#[path = "account_pending_http.rs"]
mod pending_http;
#[path = "account_qr_http.rs"]
mod qr_http;
#[path = "account_recovery_http.rs"]
mod recovery_http;
#[path = "account_replace_http.rs"]
mod replace_http;
#[path = "account_status_http.rs"]
mod status_http;

use login_http::*;
use status_http::*;

pub use manage::{
    AccountDeleteResponsePayload, AccountUnbindResponsePayload, DELETE_ACCOUNT_CONFIRM_PHRASE,
    DeleteAccountStepPayload, phone_account_router, phone_account_router_with_client,
};
pub use oauth_handoff::AccountHandoffCompletePayload;
pub use pending_http::AccountMeshJoinPayload;
pub use qr_http::{
    replay_pending_pen_revocations_with_client, spawn_temp_web_revocation_replay_loop,
};

pub const DEFAULT_LOGIN_URL: &str = "https://auth.trygoat.ai";
const MAX_BODY_BYTES: usize = 64 * 1024;
const PEN_ANSWER_CAP: u64 = 64 * 1024;
const PEN_STATUS_TIMEOUT: Duration = Duration::from_secs(5);
const PEN_MUTATION_TIMEOUT: Duration = Duration::from_secs(15);
const PEN_LOGIN_COMPLETE_TIMEOUT: Duration = Duration::from_secs(180);
/// The one unavailability that proves Pen did nothing: it was never reached.
const PEN_NOT_RUNNING: &str = "Pen daemon is not running.";

static DATA_DIR_TEMP_WEB_SESSIONS: OnceLock<
    Mutex<HashMap<PathBuf, Weak<goat2_host_mesh::temp_web_sessions::TemporaryWebSessions>>>,
> = OnceLock::new();

/// Returns a process-shared [`TemporaryWebSessions`] registry for `data_dir` so local UI,
/// `phone_router`, WS alert forwarders, and Pen service delivery dispatch share one authoritative
/// live registry and durable revocation fence.
pub fn shared_temp_web_sessions_for_data_dir(
    data_dir: &Path,
) -> Arc<goat2_host_mesh::temp_web_sessions::TemporaryWebSessions> {
    let key = std::fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
    let map_lock = DATA_DIR_TEMP_WEB_SESSIONS.get_or_init(|| Mutex::new(HashMap::new()));
    let Ok(mut map) = map_lock.lock() else {
        return goat2_host_mesh::temp_web_sessions::TemporaryWebSessions::load(data_dir);
    };
    map.retain(|_, weak| weak.strong_count() > 0);
    if let Some(existing) = map.get(&key).and_then(Weak::upgrade) {
        return existing;
    }
    let created = goat2_host_mesh::temp_web_sessions::TemporaryWebSessions::load(data_dir);
    map.insert(key, Arc::downgrade(&created));
    created
}

/// Parse a boolean env-var value (`1`, `true`, `yes`, `on`, case-insensitive).
pub fn env_truthy_str(raw: Option<&str>) -> bool {
    raw.map(str::trim)
        .is_some_and(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"))
}

pub fn env_truthy(name: &str) -> bool {
    env_truthy_str(std::env::var(name).ok().as_deref())
}

/// Injectable environment configuration for deterministic testing without process-env races.
#[derive(Clone)]
pub struct AccountHttpEnv {
    auth_gate_disabled: Option<bool>,
    github_enabled: Option<bool>,
    default_login_url: Option<String>,
}

impl AccountHttpEnv {
    pub fn from_process_env() -> Self {
        Self {
            auth_gate_disabled: None,
            github_enabled: None,
            default_login_url: None,
        }
    }

    pub fn for_test(
        auth_gate_disabled: bool,
        github_enabled: bool,
        default_login_url: impl Into<String>,
    ) -> Self {
        Self {
            auth_gate_disabled: Some(auth_gate_disabled),
            github_enabled: Some(github_enabled),
            default_login_url: Some(default_login_url.into()),
        }
    }

    fn is_auth_gate_disabled(&self) -> bool {
        self.auth_gate_disabled
            .unwrap_or_else(|| env_truthy("GOAT2_DISABLE_AUTH_GATE"))
    }

    fn is_github_enabled(&self) -> bool {
        self.github_enabled
            .unwrap_or_else(|| env_truthy("GOAT2_OAUTH_GITHUB_ENABLED"))
    }

    fn resolved_default_login_url(&self) -> String {
        if let Some(url) = &self.default_login_url {
            return url.clone();
        }
        for key in ["GOAT2_PEN_LOGIN", "GOAT2_LOGIN_URL"] {
            if let Ok(raw) = std::env::var(key)
                && let Ok(valid) = validate_login_url(&raw)
            {
                return valid;
            }
        }
        DEFAULT_LOGIN_URL.to_owned()
    }
}

#[derive(Debug, Clone)]
pub enum PenAccountError {
    Unavailable(String),
    Refused(String),
    /// A refusal with Pen's own code beside its text (`{"error", "code"}`).
    Coded {
        code: String,
        message: String,
    },
    Protocol(String),
}

/// Narrow transport abstraction over Pen's `control.sock` JSON-lines protocol.
#[async_trait]
pub trait PenAccountClient: Send + Sync + 'static {
    async fn call(&self, request: Value, timeout: Duration) -> Result<Value, PenAccountError>;
}

/// Production Pen client talking directly to this host's channel-verified `control.sock`.
pub struct SocketPenAccountClient {
    data_dir: PathBuf,
}

impl SocketPenAccountClient {
    pub fn new(data_dir: PathBuf) -> Self {
        Self { data_dir }
    }
}

#[async_trait]
impl PenAccountClient for SocketPenAccountClient {
    async fn call(&self, request: Value, timeout: Duration) -> Result<Value, PenAccountError> {
        let node = goat2_host_peer::pen::pen_node(&self.data_dir);
        let mut payload = serde_json::to_vec(&request)
            .map_err(|_| PenAccountError::Protocol("failed to encode Pen request".to_owned()))?;
        payload.push(b'\n');

        let fut = async move {
            let stream = goat2_mesh::pen::connect(&node).await.map_err(|e| match e {
                goat2_mesh::pen::ControlError::NoNode(_)
                | goat2_mesh::pen::ControlError::Node(_)
                | goat2_mesh::pen::ControlError::Unsupported => {
                    PenAccountError::Unavailable(PEN_NOT_RUNNING.to_owned())
                }
                goat2_mesh::pen::ControlError::Timeout => {
                    PenAccountError::Unavailable("Pen daemon timed out.".to_owned())
                }
                goat2_mesh::pen::ControlError::Refused(msg) => PenAccountError::Refused(msg),
                _ => PenAccountError::Unavailable("Pen control socket error.".to_owned()),
            })?;
            let mut reader = BufReader::new(stream);
            reader
                .get_mut()
                .write_all(&payload)
                .await
                .map_err(|_| PenAccountError::Unavailable("Pen socket write failed.".to_owned()))?;
            let mut line = Vec::new();
            let n = reader
                .take(PEN_ANSWER_CAP + 1)
                .read_until(b'\n', &mut line)
                .await
                .map_err(|_| PenAccountError::Unavailable("Pen socket read failed.".to_owned()))?;
            if n == 0 || line.len() as u64 > PEN_ANSWER_CAP || line.last() != Some(&b'\n') {
                return Err(PenAccountError::Protocol(
                    "Pen returned an invalid control reply.".to_owned(),
                ));
            }
            let val: Value = serde_json::from_slice(&line).map_err(|_| {
                PenAccountError::Protocol("Pen returned malformed JSON.".to_owned())
            })?;
            if let Some(err) = val.get("error").and_then(Value::as_str)
                && !val.get("steps").is_some_and(Value::is_array)
            {
                return Err(match clean_str(val.get("code"), 64) {
                    Some(code) => PenAccountError::Coded {
                        code,
                        message: sanitize_pen_error(err),
                    },
                    None => PenAccountError::Refused(sanitize_pen_error(err)),
                });
            }
            Ok(val)
        };

        tokio::time::timeout(timeout, fut)
            .await
            .map_err(|_| PenAccountError::Unavailable("Pen request timed out.".to_owned()))?
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountProvidersPayload {
    pub google: &'static str,
    pub github: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountIdentityPayload {
    pub account_id: String,
    pub email: Option<String>,
    pub display_name: Option<String>,
    pub provider: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EarlyAccessPayload {
    pub status: String,
    pub relay_allowed: bool,
    pub tier: String,
    pub hosts_used: Option<u32>,
    pub max_hosts: Option<u32>,
    pub phones_used: Option<u32>,
    pub max_phones: Option<u32>,
    pub allow_proxy: bool,
    pub monthly_cap_bytes: Option<u64>,
}

impl Default for EarlyAccessPayload {
    fn default() -> Self {
        Self {
            status: "waitlist".to_owned(),
            relay_allowed: false,
            tier: "waitlist".to_owned(),
            hosts_used: None,
            max_hosts: Some(0),
            phones_used: None,
            max_phones: Some(0),
            allow_proxy: false,
            monthly_cap_bytes: Some(0),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountStatusPayload {
    pub authenticated: bool,
    pub auth_gate_required: bool,
    pub status: String,
    pub login_url: String,
    pub providers: AccountProvidersPayload,
    pub account: Option<AccountIdentityPayload>,
    pub early_access: Option<EarlyAccessPayload>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mesh_join: Option<AccountMeshJoinPayload>,
    pub mesh_bound: bool,
    pub deletion_pending: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending_deletion_account_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending_deletion_email: Option<String>,
    pub deletion_hold: bool,
    pub active_runs_count: Option<u32>,
    pub push_devices_count: u32,
    /// Set while a fleet reset on another machine keeps this one off the account.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fleet_reset_displaced: Option<goat2_contracts::FleetResetDisplaced>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountLoginStartPayload {
    pub provider: String,
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub expires_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_in_sec: Option<i64>,
    pub interval_sec: u32,
    #[serde(rename = "directOAuthUrl", skip_serializing_if = "Option::is_none")]
    pub direct_oauth_url: Option<String>,
    /// `fleet_reset` for a sign-in that only `POST /api/account/fleet/reset` can finish.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intent: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountRedeemPayload {
    pub early_access: EarlyAccessPayload,
    pub message: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LoginRequestBody {
    provider: String,
    #[serde(default)]
    login_url: Option<String>,
    #[serde(default)]
    local_callback_origin: Option<String>,
    #[serde(default)]
    intent: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LoginCompleteRequestBody {
    provider: String,
    device_code: String,
    #[serde(default)]
    login_url: Option<String>,
    #[serde(default)]
    expires_in: Option<u64>,
    #[serde(default)]
    interval: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RedeemRequestBody {
    code: String,
    #[serde(default)]
    login_url: Option<String>,
}

#[derive(Clone)]
struct AccountHttpState {
    client: Arc<dyn PenAccountClient>,
    data_dir: Option<PathBuf>,
    host: Option<Arc<dyn crate::api::WsHost>>,
    env: AccountHttpEnv,
    ui_token: String,
    http_guard: HttpGuard,
    redeemed_cache: Arc<Mutex<Option<(String, EarlyAccessPayload, std::time::Instant)>>>,
    last_seen_account_id: Arc<Mutex<Option<String>>>,
    login_prior_accounts: Arc<Mutex<std::collections::HashMap<String, Option<String>>>>,
    pending_handoffs: oauth_handoff::PendingHandoffStore,
    http_client: reqwest::Client,
    mutation_lock: Arc<tokio::sync::Mutex<()>>,
    login_starts: Arc<LoginStartLimiter>,
    /// Keeps this data dir's shared caches registered while a router uses them.
    shared_caches: Arc<SharedAccountCaches>,
}

/// Most sign-in starts one data dir forwards to Pen within [LOGIN_START_WINDOW] (#5588). Each start asks the login
/// service for a new device code; a person retrying, cancelling or asking for a new code stays well under it.
pub(super) const LOGIN_START_LIMIT: usize = 5;
pub(super) const LOGIN_START_WINDOW: Duration = Duration::from_secs(60);

/// The rolling window behind [LOGIN_START_LIMIT], shared by every account router of one data dir. The login service
/// keeps its own limit; this one bounds what one host sends it.
#[derive(Default)]
pub(super) struct LoginStartLimiter {
    starts: Mutex<std::collections::VecDeque<std::time::Instant>>,
}

impl LoginStartLimiter {
    /// Reserves a start at the given instant, or answers how long until the oldest start in the window leaves it.
    /// Check and reservation happen under one lock, so concurrent requests cannot all pass.
    pub(super) fn try_reserve(&self, now: std::time::Instant) -> Result<(), Duration> {
        let mut starts = self
            .starts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while starts
            .front()
            .is_some_and(|oldest| now.saturating_duration_since(*oldest) >= LOGIN_START_WINDOW)
        {
            starts.pop_front();
        }
        if let Some(oldest) = starts.front()
            && starts.len() >= LOGIN_START_LIMIT
        {
            return Err(LOGIN_START_WINDOW.saturating_sub(now.saturating_duration_since(*oldest)));
        }
        starts.push_back(now);
        Ok(())
    }

    /// Gives back the start reserved at the given instant: one that never reached the login service (Pen was not
    /// up yet) must not count, or retries while Pen starts would read as too many sign-in attempts.
    pub(super) fn release(&self, reserved_at: std::time::Instant) {
        let mut starts = self
            .starts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(index) = starts.iter().position(|at| *at == reserved_at) {
            starts.remove(index);
        }
    }
}

/// The account caches every router of one data dir shares (the desktop router and the phone
/// router), so a sign-out, unbind or deletion through either clears the pending sign-ins and the
/// account state the other would use, and both count against one sign-in start limit.
pub(crate) struct SharedAccountCaches {
    // Last sign-out generation. A later completion may coalesce with the wake, but cannot
    // hide the sign-out from an already connected window.
    changes: tokio::sync::watch::Sender<u64>,
    redeemed_cache: Arc<Mutex<Option<(String, EarlyAccessPayload, std::time::Instant)>>>,
    last_seen_account_id: Arc<Mutex<Option<String>>>,
    login_prior_accounts: Arc<Mutex<std::collections::HashMap<String, Option<String>>>>,
    pending_handoffs: oauth_handoff::PendingHandoffStore,
    login_starts: Arc<LoginStartLimiter>,
}

impl SharedAccountCaches {
    pub(crate) fn watch(&self) -> tokio::sync::watch::Receiver<u64> {
        self.changes.subscribe()
    }

    pub(crate) fn changed(&self) {
        self.changes
            .send_replace(self.pending_handoffs.generation());
    }

    fn fresh() -> Arc<Self> {
        Arc::new(Self {
            changes: tokio::sync::watch::channel(0).0,
            redeemed_cache: Arc::new(Mutex::new(None)),
            last_seen_account_id: Arc::new(Mutex::new(None)),
            login_prior_accounts: Arc::new(Mutex::new(std::collections::HashMap::new())),
            pending_handoffs: oauth_handoff::PendingHandoffStore::default(),
            login_starts: Arc::new(LoginStartLimiter::default()),
        })
    }

    /// The caches for `data_dir` (one per canonical folder while any router holds them); a
    /// router without a data dir gets its own.
    pub(crate) fn for_data_dir(data_dir: Option<&std::path::Path>) -> Arc<Self> {
        type Registry =
            Mutex<std::collections::HashMap<PathBuf, std::sync::Weak<SharedAccountCaches>>>;
        static REGISTRY: std::sync::OnceLock<Registry> = std::sync::OnceLock::new();
        let Some(dir) = data_dir else {
            return Self::fresh();
        };
        let key = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        let Ok(mut map) = REGISTRY
            .get_or_init(|| Mutex::new(std::collections::HashMap::new()))
            .lock()
        else {
            return Self::fresh();
        };
        map.retain(|_, weak| weak.strong_count() > 0);
        if let Some(existing) = map.get(&key).and_then(std::sync::Weak::upgrade) {
            return existing;
        }
        let created = Self::fresh();
        map.insert(key, Arc::downgrade(&created));
        created
    }
}

impl AccountHttpState {
    fn new_for_phone(
        client: Arc<dyn PenAccountClient>,
        data_dir: Option<PathBuf>,
        env: AccountHttpEnv,
        host: Option<Arc<dyn crate::api::WsHost>>,
        http_guard: HttpGuard,
    ) -> Self {
        let mutation_lock = manage::mutation_lock_for_data_dir(data_dir.as_deref());
        let shared = SharedAccountCaches::for_data_dir(data_dir.as_deref());
        Self {
            client,
            data_dir,
            host,
            env,
            ui_token: String::new(),
            http_guard,
            redeemed_cache: shared.redeemed_cache.clone(),
            last_seen_account_id: shared.last_seen_account_id.clone(),
            login_prior_accounts: shared.login_prior_accounts.clone(),
            pending_handoffs: shared.pending_handoffs.clone(),
            http_client: oauth_handoff::build_auth_http_client(),
            mutation_lock,
            login_starts: shared.login_starts.clone(),
            shared_caches: shared,
        }
    }
}

/// Mount `/api/account/{status,login,login/complete,redeem,logout,unbind,delete}` with Bearer
/// `ui_token` auth and `http_guard` CORS/Origin enforcement.
pub fn router(data_dir: PathBuf, ui_token: String, http_guard: HttpGuard) -> Router {
    router_with_host(data_dir, None, ui_token, http_guard)
}

pub fn router_with_host(
    data_dir: PathBuf,
    host: Option<Arc<dyn crate::api::WsHost>>,
    ui_token: String,
    http_guard: HttpGuard,
) -> Router {
    router_with_client_and_host(
        Arc::new(SocketPenAccountClient::new(data_dir.clone())),
        Some(data_dir),
        host,
        AccountHttpEnv::from_process_env(),
        ui_token,
        http_guard,
    )
}

pub fn router_with_client(
    client: Arc<dyn PenAccountClient>,
    env: AccountHttpEnv,
    ui_token: String,
    http_guard: HttpGuard,
) -> Router {
    router_with_client_and_host(client, None, None, env, ui_token, http_guard)
}

pub fn router_with_client_and_host(
    client: Arc<dyn PenAccountClient>,
    data_dir: Option<PathBuf>,
    host: Option<Arc<dyn crate::api::WsHost>>,
    env: AccountHttpEnv,
    ui_token: String,
    http_guard: HttpGuard,
) -> Router {
    let mutation_lock = manage::mutation_lock_for_data_dir(data_dir.as_deref());
    let shared = SharedAccountCaches::for_data_dir(data_dir.as_deref());
    let state = AccountHttpState {
        client,
        data_dir,
        host,
        env,
        ui_token,
        http_guard,
        redeemed_cache: shared.redeemed_cache.clone(),
        last_seen_account_id: shared.last_seen_account_id.clone(),
        login_prior_accounts: shared.login_prior_accounts.clone(),
        pending_handoffs: shared.pending_handoffs.clone(),
        http_client: oauth_handoff::build_auth_http_client(),
        mutation_lock,
        login_starts: shared.login_starts.clone(),
        shared_caches: shared,
    };
    Router::new()
        .route(
            "/api/account/status",
            get(get_status).options(preflight_get),
        )
        .route(
            "/api/account/login",
            post(post_login).options(preflight_post),
        )
        .route(
            "/api/account/login/start",
            post(post_login).options(preflight_post),
        )
        .route(
            "/api/account/login/complete",
            post(post_login_complete).options(preflight_post),
        )
        .route(
            "/api/account/login/handoff",
            post(oauth_handoff::post_login_handoff).options(preflight_post),
        )
        .route(
            "/api/account/oauth/callback",
            get(oauth_handoff::get_oauth_callback),
        )
        .route(
            "/api/account/redeem",
            post(post_redeem).options(preflight_post),
        )
        .route(
            "/api/account/logout",
            post(post_logout).options(preflight_post),
        )
        .route(
            "/api/account/pending",
            get(pending_http::get_pending).options(preflight_get),
        )
        .route(
            "/api/account/pending/approve",
            post(pending_http::post_pending_approve).options(preflight_post),
        )
        .route(
            "/api/account/pending/deny",
            post(pending_http::post_pending_deny).options(preflight_post),
        )
        .route(
            "/api/account/join/cancel",
            post(pending_http::post_join_cancel).options(preflight_post),
        )
        .route(
            "/api/account/join/qr-refresh",
            post(pending_http::post_join_qr_refresh).options(preflight_post),
        )
        .route(
            "/api/account/replace-device/arm",
            post(replace_http::post_arm).options(preflight_post),
        )
        .route(
            "/api/account/replace-device/status",
            get(replace_http::get_replace_status).options(preflight_get),
        )
        .route(
            "/api/account/replace-device/cancel",
            post(replace_http::post_cancel).options(preflight_post),
        )
        .route(
            "/api/account/web-sessions",
            get(qr_http::get_web_sessions_local).options(preflight_get),
        )
        .route(
            "/api/account/web-sessions/revoke",
            post(qr_http::post_web_sessions_revoke_local).options(preflight_post),
        )
        .route(
            "/api/account/phone/bind-sign-key/pending",
            get(qr_http::get_phone_bind_pending_local).options(preflight_get),
        )
        .route(
            "/api/account/phone/bind-sign-key/approve",
            post(qr_http::post_phone_bind_approve_local).options(preflight_post),
        )
        .route(
            "/api/account/phone/bind-sign-key/deny",
            post(qr_http::post_phone_bind_deny_local).options(preflight_post),
        )
        .route(
            "/api/account/phone-admits",
            get(pending_http::get_phone_admits).options(preflight_get),
        )
        .route(
            "/api/account/phone-admits/approve",
            post(pending_http::post_phone_admit_approve).options(preflight_post),
        )
        .route(
            "/api/account/phone-admits/deny",
            post(pending_http::post_phone_admit_deny).options(preflight_post),
        )
        .route(
            "/api/account/denied",
            get(recovery_http::get_denied).options(preflight_get),
        )
        .route(
            "/api/account/denied/clear",
            post(recovery_http::post_denied_clear).options(preflight_post),
        )
        .route(
            "/api/account/fleet/reset",
            post(recovery_http::post_fleet_reset).options(preflight_post),
        )
        .route(
            "/api/account/unbind",
            post(manage::post_unbind_local).options(preflight_post),
        )
        .route(
            "/api/account/delete",
            post(manage::post_delete_local).options(preflight_post),
        )
        .with_state(state)
}

pub(crate) fn auth_ok(headers: &HeaderMap, ui_token: &str) -> bool {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .is_some_and(|given| crate::util::token_eq(given, ui_token))
}

pub(crate) fn attach_origin_cors(guard: &HttpGuard, headers: &HeaderMap, response: &mut Response) {
    if let Some(origin) = guard.allowed_origin_header(headers) {
        response
            .headers_mut()
            .insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin);
        response
            .headers_mut()
            .insert(header::VARY, HeaderValue::from_static("Origin"));
    }
}

pub(crate) fn attach_no_store_headers(response: &mut Response) {
    let h = response.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
}

pub(crate) fn cors_preflight_response(
    guard: &HttpGuard,
    headers: &HeaderMap,
    allow_methods: &'static str,
    allow_headers: &'static str,
) -> Response {
    if headers.contains_key(header::ORIGIN) && guard.allowed_origin_header(headers).is_none() {
        return StatusCode::FORBIDDEN.into_response();
    }
    let mut response = StatusCode::NO_CONTENT.into_response();
    attach_origin_cors(guard, headers, &mut response);
    let h = response.headers_mut();
    h.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static(allow_methods),
    );
    h.insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static(allow_headers),
    );
    h.insert(
        header::ACCESS_CONTROL_MAX_AGE,
        HeaderValue::from_static("600"),
    );
    response
}

pub(crate) fn json_response(status: StatusCode, body: impl Serialize) -> Response {
    let mut resp = (status, axum::Json(body)).into_response();
    attach_no_store_headers(&mut resp);
    resp
}

pub(crate) async fn read_bounded_body(
    headers: &HeaderMap,
    body: Body,
    max_bytes: usize,
) -> Result<axum::body::Bytes, Box<Response>> {
    if headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<usize>().ok())
        .is_some_and(|len| len > max_bytes)
    {
        return Err(Box::new(json_response(
            StatusCode::PAYLOAD_TOO_LARGE,
            json!({
                "error": "payload_too_large",
                "message": "request body exceeds size limit"
            }),
        )));
    }
    axum::body::to_bytes(body, max_bytes).await.map_err(|_| {
        Box::new(json_response(
            StatusCode::PAYLOAD_TOO_LARGE,
            json!({
                "error": "payload_too_large",
                "message": "request body exceeds size limit"
            }),
        ))
    })
}

async fn preflight_get(State(state): State<AccountHttpState>, headers: HeaderMap) -> Response {
    cors_preflight_response(
        &state.http_guard,
        &headers,
        "GET, OPTIONS",
        "authorization, content-type",
    )
}

async fn preflight_post(State(state): State<AccountHttpState>, headers: HeaderMap) -> Response {
    cors_preflight_response(
        &state.http_guard,
        &headers,
        "POST, OPTIONS",
        "authorization, content-type",
    )
}

#[cfg(test)]
#[path = "account_manage_http_tests.rs"]
mod manage_tests;

#[cfg(test)]
#[path = "account_qr_http_tests.rs"]
mod qr_tests;

#[cfg(test)]
#[path = "account_recovery_http_tests.rs"]
mod recovery_tests;

#[cfg(test)]
#[path = "account_http_tests.rs"]
mod tests;
