//! Local-UI HTTP routes for GOAT cloud account auth and early-access redemption (`#264` / Lane B2).
//!
//! All routes mount behind the host's `http_guard::middleware` (`Host`, `Origin`, `Sec-Fetch-Site`)
//! AND verify the local `ui_token` Bearer credential in constant time before reading request bodies.
//! Raw JWTs / entitlement tokens / assertions are NEVER returned to the browser.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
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

#[path = "account_manage_http.rs"]
mod manage;
#[path = "account_oauth_handoff.rs"]
mod oauth_handoff;
#[path = "account_pending_http.rs"]
mod pending_http;

pub use manage::{
    AccountDeleteResponsePayload, AccountUnbindResponsePayload, DELETE_ACCOUNT_CONFIRM_PHRASE,
    DeleteAccountStepPayload, phone_account_router, phone_account_router_with_client,
};
pub use oauth_handoff::AccountHandoffCompletePayload;
pub use pending_http::AccountMeshJoinPayload;

pub const DEFAULT_LOGIN_URL: &str = "https://auth.trygoat.ai";
const MAX_BODY_BYTES: usize = 64 * 1024;
const PEN_ANSWER_CAP: u64 = 64 * 1024;
const PEN_STATUS_TIMEOUT: Duration = Duration::from_secs(5);
const PEN_MUTATION_TIMEOUT: Duration = Duration::from_secs(15);
const PEN_LOGIN_COMPLETE_TIMEOUT: Duration = Duration::from_secs(180);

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

#[derive(Debug)]
pub enum PenAccountError {
    Unavailable(String),
    Refused(String),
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
                    PenAccountError::Unavailable("Pen daemon is not running.".to_owned())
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
                return Err(PenAccountError::Refused(sanitize_pen_error(err)));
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
    pub hosts_used: u32,
    pub max_hosts: Option<u32>,
    pub phones_used: u32,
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
            hosts_used: 0,
            max_hosts: Some(0),
            phones_used: 0,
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
        Self {
            client,
            data_dir,
            host,
            env,
            ui_token: String::new(),
            http_guard,
            redeemed_cache: Arc::new(Mutex::new(None)),
            last_seen_account_id: Arc::new(Mutex::new(None)),
            login_prior_accounts: Arc::new(Mutex::new(std::collections::HashMap::new())),
            pending_handoffs: oauth_handoff::PendingHandoffStore::default(),
            http_client: oauth_handoff::build_auth_http_client(),
            mutation_lock,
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
    let state = AccountHttpState {
        client,
        data_dir,
        host,
        env,
        ui_token,
        http_guard,
        redeemed_cache: Arc::new(Mutex::new(None)),
        last_seen_account_id: Arc::new(Mutex::new(None)),
        login_prior_accounts: Arc::new(Mutex::new(std::collections::HashMap::new())),
        pending_handoffs: oauth_handoff::PendingHandoffStore::default(),
        http_client: oauth_handoff::build_auth_http_client(),
        mutation_lock,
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
            "/api/account/phone-pending",
            get(pending_http::get_phone_pending).options(preflight_get),
        )
        .route(
            "/api/account/phone-pending/approve",
            post(pending_http::post_phone_pending_approve).options(preflight_post),
        )
        .route(
            "/api/account/phone-pending/deny",
            post(pending_http::post_phone_pending_deny).options(preflight_post),
        )
        .route(
            "/api/account/join/cancel",
            post(pending_http::post_join_cancel).options(preflight_post),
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

fn providers_payload(env: &AccountHttpEnv) -> AccountProvidersPayload {
    AccountProvidersPayload {
        google: "enabled",
        github: if env.is_github_enabled() {
            "enabled"
        } else {
            "disabled"
        },
    }
}

fn validate_login_url(raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() || trimmed.len() > 256 || trimmed.chars().any(char::is_control) {
        return Err("loginUrl must be a valid https URL under 256 characters");
    }
    let parsed = url::Url::parse(trimmed).map_err(|_| "loginUrl must be a valid URL")?;
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err("loginUrl must not contain credentials, query, or fragment");
    }
    match parsed.scheme() {
        "https" => {}
        "http" => {
            let is_loopback = match parsed.host() {
                Some(url::Host::Ipv4(v4)) => v4.is_loopback(),
                Some(url::Host::Ipv6(v6)) => v6.is_loopback(),
                Some(url::Host::Domain(d)) => d == "localhost",
                None => false,
            };
            if !is_loopback {
                return Err("http loginUrl is only allowed for loopback hosts");
            }
        }
        _ => return Err("loginUrl must use https"),
    }
    Ok(trimmed.to_owned())
}

fn normalize_early_access_code(raw: &str) -> Option<String> {
    let code = raw.trim().to_ascii_uppercase();
    let bytes = code.as_bytes();
    if bytes.len() != 14 || !code.starts_with("GOAT-") || bytes[9] != b'-' {
        return None;
    }
    let seg_ok = |seg: &[u8]| {
        seg.len() == 4
            && seg
                .iter()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
    };
    (seg_ok(&bytes[5..9]) && seg_ok(&bytes[10..14])).then_some(code)
}

fn clean_str(val: Option<&Value>, max_len: usize) -> Option<String> {
    val.and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= max_len && !s.chars().any(char::is_control))
        .map(str::to_owned)
}

fn sanitize_pen_error(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "Pen rejected the account request.".to_owned();
    }
    // Redact anything resembling a JWT (three dot-separated base64url segments).
    if trimmed.contains("eyJ") && trimmed.matches('.').count() >= 2 {
        return "Pen rejected the account request.".to_owned();
    }
    trimmed
        .chars()
        .filter(|c| !c.is_control())
        .take(240)
        .collect()
}

fn authenticated_non_waitlist_early_access() -> EarlyAccessPayload {
    EarlyAccessPayload {
        status: "earlyAccess".to_owned(),
        relay_allowed: true,
        tier: "free".to_owned(),
        hosts_used: 0,
        max_hosts: Some(3),
        phones_used: 0,
        max_phones: Some(2),
        allow_proxy: false,
        monthly_cap_bytes: Some(214_748_364_800),
    }
}

/// Safely decode non-secret tier/quota claims from `<data_dir>/pen/entitlement.token`.
/// Never returns or logs raw JWT bytes. Verifies accountId (when both present) and exp.
fn read_entitlement_early_access(
    data_dir: Option<&std::path::Path>,
    expected_account_id: &str,
) -> Option<EarlyAccessPayload> {
    let path = data_dir?.join("pen").join("entitlement.token");
    let raw = std::fs::read_to_string(path).ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 16 * 1024 {
        return None;
    }
    let mut parts = trimmed.split('.');
    let _header = parts.next()?;
    let payload_b64 = parts.next()?;
    let _sig = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    let decoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload_b64)
        .ok()?;
    let claims: Value = serde_json::from_slice(&decoded).ok()?;
    if !expected_account_id.is_empty()
        && let Some(tok_acct) = clean_str(claims.get("accountId"), 128)
        && tok_acct != expected_account_id
    {
        return None;
    }
    if let Some(exp) = claims.get("exp").and_then(Value::as_i64) {
        let now_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        if exp > 0 && now_secs > exp {
            return None;
        }
    }
    extract_early_access(&claims)
}

fn extract_early_access(val: &Value) -> Option<EarlyAccessPayload> {
    let src = val.get("earlyAccess").unwrap_or(val);
    let has_any = src.get("relayAllowed").is_some()
        || src.get("tier").is_some()
        || src.get("status").is_some()
        || src.get("maxHosts").is_some()
        || src.get("maxPhones").is_some()
        || src.get("monthlyCapBytes").is_some()
        || src.get("capBytes").is_some();
    if !has_any {
        return None;
    }
    let explicit_tier = clean_str(src.get("tier"), 32).map(|t| t.to_ascii_lowercase());
    let relay_allowed = src
        .get("relayAllowed")
        .and_then(Value::as_bool)
        .unwrap_or_else(|| {
            explicit_tier
                .as_deref()
                .is_some_and(|t| !t.is_empty() && t != "waitlist")
        });
    let raw_tier = explicit_tier.unwrap_or_else(|| {
        if relay_allowed {
            "free".to_owned()
        } else {
            "waitlist".to_owned()
        }
    });
    let status = if !relay_allowed || raw_tier == "waitlist" {
        "waitlist".to_owned()
    } else {
        match src
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
        {
            "active" => "active".to_owned(),
            "early_access" | "earlyAccess" | "" => "earlyAccess".to_owned(),
            _ => "waitlist".to_owned(),
        }
    };
    let to_u32 = |v: Option<&Value>| {
        v.and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or(0)
    };
    let to_opt_u32 = |v: Option<&Value>| {
        v.and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .filter(|&n| n > 0)
    };
    let hosts_used = to_u32(src.get("hostsUsed").or_else(|| src.get("activeHosts")));
    let mut max_hosts = to_opt_u32(src.get("maxHosts"));
    let phones_used = to_u32(src.get("phonesUsed").or_else(|| src.get("activePhones")));
    let mut max_phones = to_opt_u32(src.get("maxPhones"));
    let mut monthly_cap_bytes = src
        .get("monthlyCapBytes")
        .or_else(|| src.get("capBytes"))
        .and_then(Value::as_u64)
        .filter(|&n| n > 0);
    if relay_allowed {
        match raw_tier.as_str() {
            "ultra" => {
                max_hosts.get_or_insert(100);
                // Ultra tier omits maxPhones and monthlyCapBytes (unlimited -> None / JSON null).
            }
            "pro" => {
                if max_hosts.is_none() {
                    max_hosts = Some(15);
                }
                if max_phones.is_none() {
                    max_phones = Some(5);
                }
                if monthly_cap_bytes.is_none() {
                    monthly_cap_bytes = Some(1_073_741_824_000);
                }
            }
            "free" => {
                if max_hosts.is_none() {
                    max_hosts = Some(3);
                }
                if max_phones.is_none() {
                    max_phones = Some(2);
                }
                if monthly_cap_bytes.is_none() {
                    monthly_cap_bytes = Some(214_748_364_800);
                }
            }
            _ => {}
        }
    } else {
        max_hosts = Some(max_hosts.unwrap_or(0));
        max_phones = Some(max_phones.unwrap_or(0));
        monthly_cap_bytes = Some(monthly_cap_bytes.unwrap_or(0));
    }

    Some(EarlyAccessPayload {
        status,
        relay_allowed,
        tier: raw_tier,
        hosts_used,
        max_hosts,
        phones_used,
        max_phones,
        // Managed relays NEVER allow proxy traffic.
        allow_proxy: false,
        monthly_cap_bytes,
    })
}

fn build_status_payload(
    state: &AccountHttpState,
    raw: Option<&Value>,
    fallback_login_url: Option<&str>,
) -> AccountStatusPayload {
    let default_login = fallback_login_url
        .and_then(|u| validate_login_url(u).ok())
        .unwrap_or_else(|| state.env.resolved_default_login_url());
    let providers = providers_payload(&state.env);
    let deletion_hold = manage::read_deletion_hold(state.data_dir.as_deref());
    let active_runs_count = manage::host_active_runs_count(state.host.as_ref());

    let Some(v) = raw else {
        let authenticated = false;
        return AccountStatusPayload {
            authenticated,
            auth_gate_required: !state.env.is_auth_gate_disabled() && !authenticated,
            status: "anonymous".to_owned(),
            login_url: default_login,
            providers,
            account: None,
            early_access: None,
            mesh_join: None,
            mesh_bound: false,
            deletion_pending: false,
            pending_deletion_account_id: None,
            pending_deletion_email: None,
            deletion_hold,
            active_runs_count,
            push_devices_count: 0,
        };
    };

    let mesh_join = pending_http::extract_mesh_join(v);

    // Pen may return top-level AccountStatus or wrap it inside `{ "account": { ... } }`.
    let acct_src = v.get("account").filter(|a| a.is_object()).unwrap_or(v);
    let login_url = clean_str(acct_src.get("loginUrl").or_else(|| v.get("loginUrl")), 256)
        .and_then(|u| validate_login_url(&u).ok())
        .unwrap_or(default_login);

    let account_id = clean_str(
        acct_src.get("accountId").or_else(|| acct_src.get("sub")),
        128,
    );
    let bound = acct_src
        .get("bound")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let signed_in = acct_src.get("signedIn").and_then(Value::as_bool);
    let deleting = acct_src
        .get("deleting")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let push_devices_count = manage::raw_push_devices_count(v);
    let raw_email = manage::raw_extract_email(v);
    // Respect explicit signedIn=false (after local logout while mesh.json remains bound) and
    // never report a deleting account as authenticated.
    let authenticated = if deleting {
        false
    } else if let Some(explicit) = signed_in {
        explicit
    } else {
        account_id.is_some() || bound
    };

    if !authenticated {
        if let Ok(mut cache) = state.redeemed_cache.lock() {
            *cache = None;
        }
        return AccountStatusPayload {
            authenticated: false,
            auth_gate_required: !state.env.is_auth_gate_disabled(),
            status: if deleting {
                "deleting".to_owned()
            } else {
                "anonymous".to_owned()
            },
            login_url,
            providers,
            account: None,
            early_access: None,
            mesh_join,
            mesh_bound: bound,
            deletion_pending: deleting,
            pending_deletion_account_id: deleting.then_some(account_id).flatten(),
            pending_deletion_email: deleting.then_some(raw_email).flatten(),
            deletion_hold,
            active_runs_count,
            push_devices_count,
        };
    }

    let identities = acct_src
        .get("account_identities")
        .or_else(|| acct_src.get("identities"))
        .and_then(Value::as_array);
    let first_identity = identities.and_then(|arr| arr.first());
    let provider = clean_str(
        acct_src
            .get("provider")
            .or_else(|| first_identity.and_then(|id| id.get("provider"))),
        32,
    )
    .map(|p| p.to_ascii_lowercase())
    .unwrap_or_else(|| "google".to_owned());
    let email = clean_str(
        acct_src
            .get("email")
            .or_else(|| first_identity.and_then(|id| id.get("email"))),
        254,
    );
    let display_name = clean_str(
        acct_src
            .get("displayName")
            .or_else(|| first_identity.and_then(|id| id.get("displayName"))),
        128,
    );
    let canonical_id = account_id.unwrap_or_default();

    let cached_redeem = if !canonical_id.is_empty() {
        state.redeemed_cache.lock().ok().and_then(|mut guard| {
            let valid = guard.as_ref().is_some_and(|(cached_id, _, saved_at)| {
                !cached_id.is_empty()
                    && *cached_id == canonical_id
                    && saved_at.elapsed() < Duration::from_secs(60)
            });
            if !valid {
                *guard = None;
                return None;
            }
            guard.as_ref().map(|(_, ea, _)| ea.clone())
        })
    } else {
        None
    };
    let live_ea = extract_early_access(v)
        .or_else(|| extract_early_access(acct_src))
        .or_else(|| read_entitlement_early_access(state.data_dir.as_deref(), &canonical_id));
    let early_access = match (live_ea, cached_redeem) {
        // Keep a freshly redeemed relayAllowed=true result while Pen's stale waitlist JWT refreshes.
        (Some(live), Some(cached)) if !live.relay_allowed && cached.relay_allowed => cached,
        (Some(live), _) => live,
        (None, Some(cached)) => cached,
        // Preserve older-Pen compatibility (no earlyAccess field -> free tier).
        (None, None) => authenticated_non_waitlist_early_access(),
    };
    let is_waitlist = !early_access.relay_allowed || early_access.tier == "waitlist";

    AccountStatusPayload {
        authenticated: true,
        auth_gate_required: !state.env.is_auth_gate_disabled() && is_waitlist,
        status: "signed_in".to_owned(),
        login_url,
        providers,
        account: Some(AccountIdentityPayload {
            account_id: canonical_id,
            email,
            display_name,
            provider,
        }),
        early_access: Some(early_access),
        mesh_join,
        mesh_bound: bound,
        deletion_pending: false,
        pending_deletion_account_id: None,
        pending_deletion_email: None,
        deletion_hold,
        active_runs_count,
        push_devices_count,
    }
}

fn pen_error_response(err: PenAccountError) -> Response {
    match err {
        PenAccountError::Unavailable(msg) => json_response(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({ "error": "pen_unavailable", "message": msg }),
        ),
        PenAccountError::Protocol(msg) => json_response(
            StatusCode::BAD_GATEWAY,
            json!({ "error": "pen_protocol_error", "message": msg }),
        ),
        PenAccountError::Refused(msg) => {
            let lower = msg.to_ascii_lowercase();
            let (status, code) = if lower.contains("not configured") || lower.contains("disabled") {
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    "oauth_provider_not_configured",
                )
            } else if lower.contains("deleting") {
                (StatusCode::CONFLICT, "account_deleting")
            } else if lower.contains("too many requests") || lower.contains("rate limit") {
                (StatusCode::TOO_MANY_REQUESTS, "rate_limited")
            } else if lower.contains("sign in to redeem") || lower.contains("unauthorized") {
                (StatusCode::UNAUTHORIZED, "sign_in_required")
            } else if lower.contains("revoked") {
                (StatusCode::GONE, "code_revoked")
            } else if lower.contains("expired") {
                (StatusCode::GONE, "code_expired")
            } else if lower.contains("usage limit") || lower.contains("exhausted") {
                (StatusCode::CONFLICT, "code_exhausted")
            } else if lower.contains("already redeemed") || lower.contains("already") {
                (StatusCode::CONFLICT, "already_redeemed")
            } else if lower.contains("invalid") {
                (StatusCode::BAD_REQUEST, "account_request_rejected")
            } else {
                (StatusCode::BAD_GATEWAY, "pen_request_refused")
            };
            json_response(status, json!({ "error": code, "message": msg }))
        }
    }
}

async fn get_status(State(state): State<AccountHttpState>, headers: HeaderMap) -> Response {
    let mut resp = if !auth_ok(&headers, &state.ui_token) {
        let mut unauth = StatusCode::UNAUTHORIZED.into_response();
        attach_no_store_headers(&mut unauth);
        unauth
    } else {
        manage::handle_status_core(&state).await
    };
    attach_origin_cors(&state.http_guard, &headers, &mut resp);
    resp
}

fn validate_provider(raw: &str, env: &AccountHttpEnv) -> Result<&'static str, Box<Response>> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "google" => Ok("google"),
        "github" => {
            if !env.is_github_enabled() {
                return Err(Box::new(json_response(
                    StatusCode::SERVICE_UNAVAILABLE,
                    json!({
                        "error": "oauth_provider_not_configured",
                        "message": "GitHub sign-in is not configured on this host."
                    }),
                )));
            }
            Ok("github")
        }
        _ => Err(Box::new(json_response(
            StatusCode::BAD_REQUEST,
            json!({
                "error": "unsupported_provider",
                "message": "Supported providers are google and github."
            }),
        ))),
    }
}

async fn post_login(
    State(state): State<AccountHttpState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let mut resp = if !auth_ok(&headers, &state.ui_token) {
        let mut unauth = StatusCode::UNAUTHORIZED.into_response();
        attach_no_store_headers(&mut unauth);
        unauth
    } else {
        match read_bounded_body(&headers, body, MAX_BODY_BYTES).await {
            Err(r) => *r,
            Ok(bytes) => match serde_json::from_slice::<LoginRequestBody>(&bytes) {
                Err(_) => json_response(
                    StatusCode::BAD_REQUEST,
                    json!({ "error": "invalid_json", "message": "request body must be valid JSON" }),
                ),
                Ok(req) => match validate_provider(&req.provider, &state.env) {
                    Err(r) => *r,
                    Ok(provider) => {
                        let login_url = match req.login_url.as_deref() {
                            Some(raw) if !raw.trim().is_empty() => match validate_login_url(raw) {
                                Ok(u) => u,
                                Err(msg) => {
                                    let mut r = json_response(
                                        StatusCode::BAD_REQUEST,
                                        json!({ "error": "invalid_login_url", "message": msg }),
                                    );
                                    attach_origin_cors(&state.http_guard, &headers, &mut r);
                                    return r;
                                }
                            },
                            _ => state.env.resolved_default_login_url(),
                        };
                        let local_callback_origin = match req.local_callback_origin.as_deref() {
                            Some(raw) if !raw.trim().is_empty() => {
                                match oauth_handoff::validate_local_callback_origin(raw) {
                                    Ok(origin) => Some(origin),
                                    Err(msg) => {
                                        let mut r = json_response(
                                            StatusCode::BAD_REQUEST,
                                            json!({
                                                "error": "invalid_local_callback_origin",
                                                "message": msg
                                            }),
                                        );
                                        attach_origin_cors(&state.http_guard, &headers, &mut r);
                                        return r;
                                    }
                                }
                            }
                            _ => None,
                        };
                        if let Some(mut r) = manage::reject_if_deleting(&state).await {
                            attach_origin_cors(&state.http_guard, &headers, &mut r);
                            return r;
                        }
                        let pen_req = json!({
                            "op": "account.login",
                            "provider": provider,
                            "loginUrl": login_url,
                            "wait": false,
                        });
                        match state.client.call(pen_req, PEN_MUTATION_TIMEOUT).await {
                            Err(err) => pen_error_response(err),
                            Ok(val) => {
                                let device_code = clean_str(val.get("deviceCode"), 512);
                                let user_code = clean_str(val.get("userCode"), 64);
                                let verification_uri = clean_str(val.get("verificationUri"), 512)
                                    .filter(|u| {
                                        url::Url::parse(u)
                                            .is_ok_and(|p| matches!(p.scheme(), "https" | "http"))
                                    });
                                match (device_code, user_code, verification_uri) {
                                    (
                                        Some(device_code),
                                        Some(user_code),
                                        Some(verification_uri),
                                    ) => {
                                        let now_ms = SystemTime::now()
                                            .duration_since(UNIX_EPOCH)
                                            .map(|d| d.as_millis() as i64)
                                            .unwrap_or(0);
                                        let explicit_expires_in = val
                                            .get("expiresIn")
                                            .or_else(|| val.get("expiresInSec"))
                                            .and_then(Value::as_i64)
                                            .filter(|&s| s > 0);
                                        let (expires_at_ms, expires_in_sec) = if let Some(secs) =
                                            explicit_expires_in
                                        {
                                            (now_ms.saturating_add(secs.saturating_mul(1000)), secs)
                                        } else if let Some(raw_exp) = val
                                            .get("expiresAtMs")
                                            .or_else(|| val.get("expiresAt"))
                                            .and_then(Value::as_i64)
                                            .filter(|&v| v > 0)
                                        {
                                            let ms = if raw_exp < 10_000_000_000 {
                                                raw_exp.saturating_mul(1000)
                                            } else {
                                                raw_exp
                                            };
                                            let secs =
                                                ((ms.saturating_sub(now_ms)) / 1000).clamp(1, 3600);
                                            (ms, secs)
                                        } else {
                                            (now_ms.saturating_add(600_000), 600)
                                        };
                                        let interval_sec = val
                                            .get("intervalSec")
                                            .or_else(|| val.get("interval"))
                                            .and_then(Value::as_u64)
                                            .and_then(|n| u32::try_from(n).ok())
                                            .filter(|&n| n > 0)
                                            .unwrap_or(5);
                                        let resp_provider = clean_str(val.get("provider"), 32)
                                            .map(|p| p.to_ascii_lowercase())
                                            .unwrap_or_else(|| provider.to_owned());
                                        let handoff_nonce = oauth_handoff::generate_handoff_nonce();
                                        let direct_oauth_url =
                                            local_callback_origin.as_deref().and_then(|origin| {
                                                oauth_handoff::build_direct_oauth_url(
                                                    &login_url,
                                                    &resp_provider,
                                                    &user_code,
                                                    origin,
                                                    &handoff_nonce,
                                                )
                                            });
                                        let prior_account = state
                                            .last_seen_account_id
                                            .lock()
                                            .ok()
                                            .and_then(|g| g.clone());
                                        if let Ok(mut priors) = state.login_prior_accounts.lock() {
                                            if priors.len() >= 16 {
                                                priors.clear();
                                            }
                                            priors.insert(device_code.clone(), prior_account);
                                        }
                                        state.pending_handoffs.insert(
                                            oauth_handoff::PendingHandoff {
                                                nonce: handoff_nonce,
                                                device_code: device_code.clone(),
                                                provider: resp_provider.clone(),
                                                login_url: login_url.clone(),
                                                expires_at_ms,
                                            },
                                            now_ms,
                                        );
                                        json_response(
                                            StatusCode::OK,
                                            AccountLoginStartPayload {
                                                provider: resp_provider,
                                                device_code,
                                                user_code,
                                                verification_uri,
                                                expires_at_ms,
                                                expires_in_sec: Some(expires_in_sec),
                                                interval_sec,
                                                direct_oauth_url,
                                            },
                                        )
                                    }
                                    _ => json_response(
                                        StatusCode::BAD_GATEWAY,
                                        json!({
                                            "error": "incomplete_device_flow",
                                            "message": "Pen did not return a complete device authorization flow."
                                        }),
                                    ),
                                }
                            }
                        }
                    }
                },
            },
        }
    };
    attach_origin_cors(&state.http_guard, &headers, &mut resp);
    resp
}

async fn post_login_complete(
    State(state): State<AccountHttpState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let mut resp = if !auth_ok(&headers, &state.ui_token) {
        let mut unauth = StatusCode::UNAUTHORIZED.into_response();
        attach_no_store_headers(&mut unauth);
        unauth
    } else {
        match read_bounded_body(&headers, body, MAX_BODY_BYTES).await {
            Err(r) => *r,
            Ok(bytes) => match serde_json::from_slice::<LoginCompleteRequestBody>(&bytes) {
                Err(_) => json_response(
                    StatusCode::BAD_REQUEST,
                    json!({ "error": "invalid_json", "message": "request body must be valid JSON" }),
                ),
                Ok(req) => match validate_provider(&req.provider, &state.env) {
                    Err(r) => *r,
                    Ok(provider) => {
                        let device_code = req.device_code.trim();
                        if device_code.is_empty()
                            || device_code.len() > 512
                            || device_code.chars().any(char::is_control)
                        {
                            let mut r = json_response(
                                StatusCode::BAD_REQUEST,
                                json!({
                                    "error": "invalid_device_code",
                                    "message": "deviceCode is required"
                                }),
                            );
                            attach_origin_cors(&state.http_guard, &headers, &mut r);
                            return r;
                        }
                        let login_url = match req.login_url.as_deref() {
                            Some(raw) if !raw.trim().is_empty() => match validate_login_url(raw) {
                                Ok(u) => u,
                                Err(msg) => {
                                    let mut r = json_response(
                                        StatusCode::BAD_REQUEST,
                                        json!({ "error": "invalid_login_url", "message": msg }),
                                    );
                                    attach_origin_cors(&state.http_guard, &headers, &mut r);
                                    return r;
                                }
                            },
                            _ => state.env.resolved_default_login_url(),
                        };
                        let expires_in = req
                            .expires_in
                            .filter(|&secs| secs > 0 && secs <= 3600)
                            .unwrap_or(600);
                        let interval = req
                            .interval
                            .filter(|&secs| secs > 0 && secs <= 30)
                            .unwrap_or(2);
                        if let Some(mut r) = manage::reject_if_deleting(&state).await {
                            attach_origin_cors(&state.http_guard, &headers, &mut r);
                            return r;
                        }
                        let pen_req = json!({
                            "op": "account.login.complete",
                            "provider": provider,
                            "deviceCode": device_code,
                            "loginUrl": login_url,
                            "expiresIn": expires_in,
                            "interval": interval,
                            "hasHostPhones": pending_http::host_has_paired_phones_flag(state.data_dir.as_deref()),
                        });
                        let prior_account_id = state
                            .login_prior_accounts
                            .lock()
                            .ok()
                            .and_then(|g| g.get(device_code).cloned())
                            .flatten();
                        match state.client.call(pen_req, PEN_LOGIN_COMPLETE_TIMEOUT).await {
                            Err(err) => {
                                // Only recover via account.status on transient timeout/already-consumed
                                // races — never swallow explicit denial/conflict/other-mesh errors or
                                // return a pre-existing signed-in Account A when Account B failed.
                                let recoverable = match &err {
                                    PenAccountError::Unavailable(_) => true,
                                    PenAccountError::Refused(msg) => {
                                        let lower = msg.to_ascii_lowercase();
                                        !lower.contains("denied")
                                            && !lower.contains("other mesh")
                                            && !lower.contains("deleting")
                                            && !lower.contains("conflict")
                                    }
                                    PenAccountError::Protocol(_) => false,
                                };
                                if recoverable
                                    && let Ok(status_val) = state
                                        .client
                                        .call(json!({ "op": "account.status" }), PEN_STATUS_TIMEOUT)
                                        .await
                                {
                                    let recovered = build_status_payload(
                                        &state,
                                        Some(&status_val),
                                        Some(&login_url),
                                    );
                                    let recovered_id =
                                        recovered.account.as_ref().map(|a| a.account_id.as_str());
                                    let same_as_prior = prior_account_id.is_some()
                                        && recovered_id == prior_account_id.as_deref();
                                    if recovered.authenticated && !same_as_prior {
                                        if let Ok(mut cache) = state.redeemed_cache.lock() {
                                            *cache = None;
                                        }
                                        if let Ok(mut last) = state.last_seen_account_id.lock() {
                                            *last = recovered
                                                .account
                                                .as_ref()
                                                .map(|a| a.account_id.clone());
                                        }
                                        if let Ok(mut priors) = state.login_prior_accounts.lock() {
                                            priors.remove(device_code);
                                        }
                                        let mut ok_resp = json_response(StatusCode::OK, recovered);
                                        attach_origin_cors(
                                            &state.http_guard,
                                            &headers,
                                            &mut ok_resp,
                                        );
                                        return ok_resp;
                                    }
                                }
                                pen_error_response(err)
                            }
                            Ok(val) => {
                                if let Ok(mut cache) = state.redeemed_cache.lock() {
                                    *cache = None;
                                }
                                let payload =
                                    build_status_payload(&state, Some(&val), Some(&login_url));
                                if let Ok(mut last) = state.last_seen_account_id.lock() {
                                    *last = payload
                                        .authenticated
                                        .then(|| {
                                            payload.account.as_ref().map(|a| a.account_id.clone())
                                        })
                                        .flatten();
                                }
                                if let Ok(mut priors) = state.login_prior_accounts.lock() {
                                    priors.remove(device_code);
                                }
                                json_response(StatusCode::OK, payload)
                            }
                        }
                    }
                },
            },
        }
    };
    attach_origin_cors(&state.http_guard, &headers, &mut resp);
    resp
}

async fn post_redeem(
    State(state): State<AccountHttpState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let mut resp = if !auth_ok(&headers, &state.ui_token) {
        let mut unauth = StatusCode::UNAUTHORIZED.into_response();
        attach_no_store_headers(&mut unauth);
        unauth
    } else {
        match read_bounded_body(&headers, body, MAX_BODY_BYTES).await {
            Err(r) => *r,
            Ok(bytes) => match serde_json::from_slice::<RedeemRequestBody>(&bytes) {
                Err(_) => json_response(
                    StatusCode::BAD_REQUEST,
                    json!({ "error": "invalid_json", "message": "request body must be valid JSON" }),
                ),
                Ok(req) => match normalize_early_access_code(&req.code) {
                    None => json_response(
                        StatusCode::BAD_REQUEST,
                        json!({
                            "error": "invalid_early_access_code",
                            "message": "Invalid invite code. Expected GOAT-XXXX-XXXX."
                        }),
                    ),
                    Some(code) => {
                        if let Some(mut r) = manage::reject_if_deleting(&state).await {
                            attach_origin_cors(&state.http_guard, &headers, &mut r);
                            return r;
                        }
                        let mut pen_req = json!({
                            "op": "account.early_access.redeem",
                            "code": code,
                        });
                        if let Some(raw) = req.login_url.as_deref().filter(|s| !s.trim().is_empty())
                        {
                            match validate_login_url(raw) {
                                Ok(u) => {
                                    pen_req["loginUrl"] = Value::String(u);
                                }
                                Err(msg) => {
                                    let mut r = json_response(
                                        StatusCode::BAD_REQUEST,
                                        json!({ "error": "invalid_login_url", "message": msg }),
                                    );
                                    attach_origin_cors(&state.http_guard, &headers, &mut r);
                                    return r;
                                }
                            }
                        }
                        match state.client.call(pen_req, PEN_MUTATION_TIMEOUT).await {
                            Err(err) => pen_error_response(err),
                            Ok(val) => {
                                let ea = extract_early_access(&val).unwrap_or_default();
                                let acct_id = clean_str(val.get("accountId"), 128)
                                    .or_else(|| {
                                        state
                                            .last_seen_account_id
                                            .lock()
                                            .ok()
                                            .and_then(|g| g.clone())
                                    })
                                    .unwrap_or_default();
                                if !acct_id.is_empty()
                                    && let Ok(mut cache) = state.redeemed_cache.lock()
                                {
                                    *cache = Some((acct_id, ea.clone(), std::time::Instant::now()));
                                }
                                let message = if ea.relay_allowed {
                                    format!("Early access unlocked ({} tier).", ea.tier)
                                } else {
                                    format!("Early access status updated ({}).", ea.status)
                                };
                                json_response(
                                    StatusCode::OK,
                                    AccountRedeemPayload {
                                        early_access: ea,
                                        message,
                                    },
                                )
                            }
                        }
                    }
                },
            },
        }
    };
    attach_origin_cors(&state.http_guard, &headers, &mut resp);
    resp
}

async fn post_logout(
    State(state): State<AccountHttpState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let mut resp = if !auth_ok(&headers, &state.ui_token) {
        let mut unauth = StatusCode::UNAUTHORIZED.into_response();
        attach_no_store_headers(&mut unauth);
        unauth
    } else {
        manage::handle_logout_core(&state, &headers, body).await
    };
    attach_origin_cors(&state.http_guard, &headers, &mut resp);
    resp
}

#[cfg(test)]
#[path = "account_manage_http_tests.rs"]
mod manage_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::SocketAddr;

    struct MockPenClient {
        handler: Box<dyn Fn(Value) -> Result<Value, PenAccountError> + Send + Sync>,
    }

    #[async_trait]
    impl PenAccountClient for MockPenClient {
        async fn call(&self, request: Value, _timeout: Duration) -> Result<Value, PenAccountError> {
            (self.handler)(request)
        }
    }

    async fn spawn_guarded_app(
        client: Arc<dyn PenAccountClient>,
        env: AccountHttpEnv,
        token: &str,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr: SocketAddr = listener.local_addr().unwrap();
        let guard = HttpGuard::for_server(addr.port());
        let app = router_with_client(client, env, token.to_owned(), guard.clone()).layer(
            axum::middleware::from_fn_with_state(guard, crate::http_guard::middleware),
        );
        let handle = tokio::spawn(async move {
            let _ = axum::serve(
                listener,
                app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await;
        });
        (format!("http://127.0.0.1:{}", addr.port()), handle)
    }

    fn http_client() -> reqwest::Client {
        reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap()
    }

    #[tokio::test]
    async fn unauthenticated_and_cross_origin_requests_are_rejected() {
        let client = Arc::new(MockPenClient {
            handler: Box::new(|_| Ok(json!({}))),
        });
        let (base, handle) = spawn_guarded_app(
            client,
            AccountHttpEnv::for_test(false, false, DEFAULT_LOGIN_URL),
            "secret-ui-token",
        )
        .await;
        let http = http_client();

        // 1. Missing Bearer token -> 401
        let resp = http
            .get(format!("{base}/api/account/status"))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::UNAUTHORIZED);

        // 2. Disallowed cross-origin Origin header -> 403 by HttpGuard
        let resp = http
            .get(format!("{base}/api/account/status"))
            .header("origin", "https://evil.example")
            .bearer_auth("secret-ui-token")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::FORBIDDEN);

        // 3. Cross-site Sec-Fetch-Site without allowlisted Origin -> 403
        let resp = http
            .post(format!("{base}/api/account/logout"))
            .header("sec-fetch-site", "cross-site")
            .bearer_auth("secret-ui-token")
            .body("{}")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::FORBIDDEN);
        handle.abort();
    }

    #[tokio::test]
    async fn status_auth_gate_flag_and_disabled_github_provider_503() {
        let client = Arc::new(MockPenClient {
            handler: Box::new(|_| Ok(json!({ "bound": false }))),
        });
        let (base, handle) = spawn_guarded_app(
            client.clone(),
            AccountHttpEnv::for_test(false, false, DEFAULT_LOGIN_URL),
            "tok",
        )
        .await;
        let http = http_client();

        let resp = http
            .get(format!("{base}/api/account/status"))
            .bearer_auth("tok")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::OK);
        assert_eq!(
            resp.headers()
                .get("cache-control")
                .and_then(|v| v.to_str().ok()),
            Some("no-store")
        );
        let body: Value = resp.json().await.unwrap();
        assert_eq!(body["authenticated"], false);
        assert_eq!(body["authGateRequired"], true);
        assert_eq!(body["status"], "anonymous");
        assert_eq!(body["loginUrl"], DEFAULT_LOGIN_URL);
        assert_eq!(body["providers"]["google"], "enabled");
        assert_eq!(body["providers"]["github"], "disabled");
        assert!(body["account"].is_null());
        assert!(body["earlyAccess"].is_null());

        // Disabled GitHub returns 503 oauth_provider_not_configured.
        let resp = http
            .post(format!("{base}/api/account/login"))
            .bearer_auth("tok")
            .header("content-type", "application/json")
            .body(r#"{"provider":"github"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::SERVICE_UNAVAILABLE);
        let err_body: Value = resp.json().await.unwrap();
        assert_eq!(err_body["error"], "oauth_provider_not_configured");
        handle.abort();

        // GOAT2_DISABLE_AUTH_GATE=1 flips authGateRequired -> false.
        let (base_dis, handle_dis) = spawn_guarded_app(
            client,
            AccountHttpEnv::for_test(true, false, DEFAULT_LOGIN_URL),
            "tok",
        )
        .await;
        let body: Value = http
            .get(format!("{base_dis}/api/account/status"))
            .bearer_auth("tok")
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(body["authenticated"], false);
        assert_eq!(body["authGateRequired"], false);
        handle_dis.abort();
    }

    #[tokio::test]
    async fn login_redeem_logout_flow_strips_raw_jwts_and_enforces_allow_proxy_false() {
        let signed_in = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let signed_in_cb = signed_in.clone();
        let client = Arc::new(MockPenClient {
            handler: Box::new(move |req| match req.get("op").and_then(Value::as_str) {
                Some("account.login") => Ok(json!({
                    "provider": "google",
                    "deviceCode": "dev_123",
                    "userCode": "ABCD-EFGH",
                    "verificationUri": "https://auth.trygoat.ai/device?code=ABCD-EFGH",
                    "expiresAt": 1796560000000_i64,
                    "interval": 5,
                    "entitlement": "eyJhbGciOiJFZERTQSJ9.secret.sig"
                })),
                Some("account.login.complete") => {
                    signed_in_cb.store(true, std::sync::atomic::Ordering::SeqCst);
                    Ok(json!({
                        "provider": "google",
                        "loginUrl": "https://auth.trygoat.ai",
                        "entitlement": "eyJhbGciOiJFZERTQSJ9.secret.sig",
                        "account": {
                            "bound": true,
                            "accountId": "acct_42",
                            "provider": "google",
                            "account_identities": [{
                                "provider": "google",
                                "email": "jun@trygoat.ai",
                                "displayName": "Jun"
                            }]
                        }
                    }))
                }
                Some("account.early_access.redeem") => Ok(json!({
                    "accountId": "acct_42",
                    "status": "early_access",
                    "relayAllowed": true,
                    "tier": "pro",
                    "maxHosts": 15,
                    "maxPhones": 5,
                    "allowProxy": true,
                    "capBytes": 1073741824000_u64,
                    "entitlement": "eyJhbGciOiJFZERTQSJ9.rawjwt.shouldneverleak"
                })),
                Some("account.status") => {
                    if signed_in_cb.load(std::sync::atomic::Ordering::SeqCst) {
                        Ok(json!({
                            "bound": true,
                            "accountId": "acct_42",
                            "provider": "google",
                            "account_identities": [{
                                "provider": "google",
                                "email": "jun@trygoat.ai",
                                "displayName": "Jun"
                            }]
                        }))
                    } else {
                        Ok(json!({ "bound": false }))
                    }
                }
                Some("account.logout") => {
                    signed_in_cb.store(false, std::sync::atomic::Ordering::SeqCst);
                    Ok(json!({ "signedOut": true }))
                }
                other => Err(PenAccountError::Refused(format!("unexpected op {other:?}"))),
            }),
        });
        let (base, handle) = spawn_guarded_app(
            client,
            AccountHttpEnv::for_test(false, false, DEFAULT_LOGIN_URL),
            "tok",
        )
        .await;
        let http = http_client();

        // 1. Start device login
        let resp = http
            .post(format!("{base}/api/account/login"))
            .bearer_auth("tok")
            .header("content-type", "application/json")
            .body(r#"{"provider":"google"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::OK);
        let text_start = resp.text().await.unwrap();
        assert!(!text_start.contains("eyJ"));
        let start: Value = serde_json::from_str(&text_start).unwrap();
        assert_eq!(start["deviceCode"], "dev_123");
        assert_eq!(start["userCode"], "ABCD-EFGH");
        assert_eq!(start["intervalSec"], 5);
        assert_eq!(start["expiresAtMs"], 1796560000000_i64);

        // 2. Complete device login
        let resp = http
            .post(format!("{base}/api/account/login/complete"))
            .bearer_auth("tok")
            .header("content-type", "application/json")
            .body(r#"{"provider":"google","deviceCode":"dev_123"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::OK);
        let text_complete = resp.text().await.unwrap();
        assert!(!text_complete.contains("eyJ"));
        let complete: Value = serde_json::from_str(&text_complete).unwrap();
        assert_eq!(complete["authenticated"], true);
        assert_eq!(complete["authGateRequired"], false);
        assert_eq!(complete["account"]["accountId"], "acct_42");
        assert_eq!(complete["account"]["email"], "jun@trygoat.ai");
        assert_eq!(complete["earlyAccess"]["allowProxy"], false);

        // 3. Redeem invite code (malformed rejected, valid succeeds with allowProxy=false & zero JWT)
        let bad = http
            .post(format!("{base}/api/account/redeem"))
            .bearer_auth("tok")
            .header("content-type", "application/json")
            .body(r#"{"code":"NOT-A-CODE"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(bad.status(), reqwest::StatusCode::BAD_REQUEST);

        let resp = http
            .post(format!("{base}/api/account/redeem"))
            .bearer_auth("tok")
            .header("content-type", "application/json")
            .body(r#"{"code":"goat-ab12-cd34"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::OK);
        let text_redeem = resp.text().await.unwrap();
        assert!(!text_redeem.contains("eyJ"));
        let redeem: Value = serde_json::from_str(&text_redeem).unwrap();
        assert_eq!(redeem["earlyAccess"]["status"], "earlyAccess");
        assert_eq!(redeem["earlyAccess"]["relayAllowed"], true);
        assert_eq!(redeem["earlyAccess"]["tier"], "pro");
        assert_eq!(redeem["earlyAccess"]["maxHosts"], 15);
        assert_eq!(redeem["earlyAccess"]["maxPhones"], 5);
        assert_eq!(redeem["earlyAccess"]["allowProxy"], false);
        assert_eq!(redeem["earlyAccess"]["monthlyCapBytes"], 1073741824000_u64);

        // 4. Subsequent GET /api/account/status reflects redeemed early access
        let status_after: Value = http
            .get(format!("{base}/api/account/status"))
            .bearer_auth("tok")
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(status_after["earlyAccess"]["relayAllowed"], true);
        assert_eq!(status_after["earlyAccess"]["allowProxy"], false);

        // 5. Logout resets authenticated -> false
        let resp = http
            .post(format!("{base}/api/account/logout"))
            .bearer_auth("tok")
            .header("content-type", "application/json")
            .body("{}")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::OK);
        let logged_out: Value = resp.json().await.unwrap();
        assert_eq!(logged_out["authenticated"], false);
        assert_eq!(logged_out["authGateRequired"], true);
        assert!(logged_out["account"].is_null());
        assert!(logged_out["earlyAccess"].is_null());
        handle.abort();
    }

    #[tokio::test]
    async fn login_complete_passes_expires_and_interval_and_does_not_falsely_waitlist() {
        let captured_complete_req = Arc::new(Mutex::new(None::<Value>));
        let captured_cb = captured_complete_req.clone();
        let client = Arc::new(MockPenClient {
            handler: Box::new(move |req| match req.get("op").and_then(Value::as_str) {
                Some("account.login.complete") => {
                    *captured_cb.lock().unwrap() = Some(req);
                    Ok(json!({
                        "provider": "google",
                        "loginUrl": "https://auth.trygoat.ai",
                        "account": {
                            "bound": true,
                            "accountId": "acct_ultra_1",
                            "provider": "google",
                            "account_identities": [{
                                "provider": "google",
                                "email": "jun@lidgeai.com",
                                "displayName": "Jun"
                            }]
                        }
                    }))
                }
                other => Err(PenAccountError::Refused(format!("unexpected op {other:?}"))),
            }),
        });
        let (base, handle) = spawn_guarded_app(
            client,
            AccountHttpEnv::for_test(false, false, DEFAULT_LOGIN_URL),
            "tok",
        )
        .await;
        let http = http_client();

        let resp = http
            .post(format!("{base}/api/account/login/complete"))
            .bearer_auth("tok")
            .header("content-type", "application/json")
            .body(r#"{"provider":"google","deviceCode":"dev_abc"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::OK);
        let body: Value = resp.json().await.unwrap();
        assert_eq!(body["authenticated"], true);
        assert_eq!(body["authGateRequired"], false);
        assert_eq!(body["earlyAccess"]["relayAllowed"], true);
        assert_ne!(body["earlyAccess"]["tier"], "waitlist");
        assert_ne!(body["earlyAccess"]["status"], "waitlist");
        assert_eq!(body["earlyAccess"]["allowProxy"], false);

        let sent = captured_complete_req
            .lock()
            .unwrap()
            .clone()
            .expect("captured pen request");
        assert_eq!(sent["expiresIn"], 600);
        assert_eq!(sent["interval"], 2);
        assert_eq!(sent["deviceCode"], "dev_abc");
        handle.abort();
    }

    #[tokio::test]
    async fn login_complete_recovers_200_via_account_status_when_code_already_consumed() {
        let client = Arc::new(MockPenClient {
            handler: Box::new(move |req| match req.get("op").and_then(Value::as_str) {
                Some("account.login.complete") => Err(PenAccountError::Refused(
                    "device code already used or expired".to_owned(),
                )),
                Some("account.status") => Ok(json!({
                    "bound": true,
                    "accountId": "acct_already_signed_in",
                    "provider": "google",
                    "account_identities": [{
                        "provider": "google",
                        "email": "jun@lidgeai.com",
                        "displayName": "Jun"
                    }]
                })),
                other => Err(PenAccountError::Refused(format!("unexpected op {other:?}"))),
            }),
        });
        let (base, handle) = spawn_guarded_app(
            client,
            AccountHttpEnv::for_test(false, false, DEFAULT_LOGIN_URL),
            "tok",
        )
        .await;
        let http = http_client();

        let resp = http
            .post(format!("{base}/api/account/login/complete"))
            .bearer_auth("tok")
            .header("content-type", "application/json")
            .body(
                r#"{"provider":"google","deviceCode":"dev_consumed","expiresIn":300,"interval":3}"#,
            )
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::OK);
        let body: Value = resp.json().await.unwrap();
        assert_eq!(body["authenticated"], true);
        assert_eq!(body["authGateRequired"], false);
        assert_eq!(body["account"]["accountId"], "acct_already_signed_in");
        assert_eq!(body["earlyAccess"]["relayAllowed"], true);
        assert_ne!(body["earlyAccess"]["tier"], "waitlist");
        handle.abort();
    }

    #[tokio::test]
    async fn explicit_waitlist_preserved_and_entitlement_claims_decoded_without_leaking_jwt() {
        // 1. Explicit waitlist from Pen stays waitlist.
        let waitlist_client = Arc::new(MockPenClient {
            handler: Box::new(|_| {
                Ok(json!({
                    "bound": true,
                    "accountId": "acct_waitlist",
                    "earlyAccess": {
                        "status": "waitlist",
                        "relayAllowed": false,
                        "tier": "waitlist"
                    }
                }))
            }),
        });
        let (base_wl, handle_wl) = spawn_guarded_app(
            waitlist_client,
            AccountHttpEnv::for_test(false, false, DEFAULT_LOGIN_URL),
            "tok",
        )
        .await;
        let http = http_client();
        let wl: Value = http
            .get(format!("{base_wl}/api/account/status"))
            .bearer_auth("tok")
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(wl["authenticated"], true);
        assert_eq!(wl["earlyAccess"]["status"], "waitlist");
        assert_eq!(wl["earlyAccess"]["tier"], "waitlist");
        assert_eq!(wl["earlyAccess"]["relayAllowed"], false);
        handle_wl.abort();

        // 2. Non-secret claims decoded from <data_dir>/pen/entitlement.token without exposing JWT
        //    (e.g., jun@lidgeai.com ultra entitlement with capBytes: 0 -> maxHosts: 100, unmetered).
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("pen")).unwrap();
        let payload_b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(
            br#"{"accountId":"acct_c7c1db28c7e8800027425fdb","tier":"ultra","relayAllowed":true,"capBytes":0,"allowProxy":true}"#,
        );
        let fake_jwt = format!("eyJhbGciOiJFZERTQSJ9.{payload_b64}.secret_sig_never_leak");
        std::fs::write(dir.path().join("pen").join("entitlement.token"), &fake_jwt).unwrap();

        let ultra_client = Arc::new(MockPenClient {
            handler: Box::new(|_| {
                Ok(json!({
                    "bound": true,
                    "accountId": "acct_c7c1db28c7e8800027425fdb",
                    "provider": "google",
                    "account_identities": [{
                        "provider": "google",
                        "email": "jun@lidgeai.com",
                        "displayName": "Jun"
                    }]
                }))
            }),
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr: SocketAddr = listener.local_addr().unwrap();
        let guard = HttpGuard::for_server(addr.port());
        let app = router_with_client_and_host(
            ultra_client,
            Some(dir.path().to_path_buf()),
            None,
            AccountHttpEnv::for_test(false, false, DEFAULT_LOGIN_URL),
            "tok".to_owned(),
            guard.clone(),
        )
        .layer(axum::middleware::from_fn_with_state(
            guard,
            crate::http_guard::middleware,
        ));
        let handle_u = tokio::spawn(async move {
            let _ = axum::serve(
                listener,
                app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await;
        });

        let resp_text = http
            .get(format!(
                "http://127.0.0.1:{}/api/account/status",
                addr.port()
            ))
            .bearer_auth("tok")
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(!resp_text.contains("secret_sig_never_leak"));
        assert!(!resp_text.contains("eyJ"));
        let ultra: Value = serde_json::from_str(&resp_text).unwrap();
        assert_eq!(ultra["authenticated"], true);
        assert_eq!(ultra["account"]["email"], "jun@lidgeai.com");
        assert_eq!(ultra["earlyAccess"]["tier"], "ultra");
        assert_eq!(ultra["earlyAccess"]["status"], "earlyAccess");
        assert_eq!(ultra["earlyAccess"]["relayAllowed"], true);
        assert_eq!(ultra["earlyAccess"]["maxHosts"], 100);
        assert!(ultra["earlyAccess"]["maxPhones"].is_null());
        assert!(ultra["earlyAccess"]["monthlyCapBytes"].is_null());
        assert_eq!(ultra["earlyAccess"]["allowProxy"], false);
        handle_u.abort();
    }

    #[tokio::test]
    async fn status_handles_signed_out_deleting_waitlist_and_pen_unavailable() {
        let http = http_client();

        // 1. Explicit signedIn=false while mesh remains bound -> anonymous, authGateRequired=true.
        let client_signed_out = Arc::new(MockPenClient {
            handler: Box::new(|_| {
                Ok(json!({
                    "bound": true,
                    "signedIn": false,
                    "accountId": "acct_old",
                    "deleting": false
                }))
            }),
        });
        let (base, handle) = spawn_guarded_app(
            client_signed_out,
            AccountHttpEnv::for_test(false, false, DEFAULT_LOGIN_URL),
            "tok",
        )
        .await;
        let body: Value = http
            .get(format!("{base}/api/account/status"))
            .bearer_auth("tok")
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(body["authenticated"], false);
        assert_eq!(body["authGateRequired"], true);
        assert_eq!(body["status"], "anonymous");
        handle.abort();

        // 2. deleting=true -> NOT authenticated even if accountId is present.
        let client_deleting = Arc::new(MockPenClient {
            handler: Box::new(|_| {
                Ok(json!({
                    "bound": true,
                    "signedIn": false,
                    "accountId": "acct_del",
                    "deleting": true
                }))
            }),
        });
        let (base, handle) = spawn_guarded_app(
            client_deleting,
            AccountHttpEnv::for_test(false, false, DEFAULT_LOGIN_URL),
            "tok",
        )
        .await;
        let body: Value = http
            .get(format!("{base}/api/account/status"))
            .bearer_auth("tok")
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(body["authenticated"], false);
        assert_eq!(body["status"], "deleting");
        handle.abort();

        // 3. Authenticated waitlist user -> authGateRequired=true (unless GOAT2_DISABLE_AUTH_GATE=1).
        let client_waitlist = Arc::new(MockPenClient {
            handler: Box::new(|_| {
                Ok(json!({
                    "bound": true,
                    "signedIn": true,
                    "accountId": "acct_wl",
                    "earlyAccess": { "status": "waitlist", "tier": "waitlist", "relayAllowed": false }
                }))
            }),
        });
        let (base, handle) = spawn_guarded_app(
            client_waitlist.clone(),
            AccountHttpEnv::for_test(false, false, DEFAULT_LOGIN_URL),
            "tok",
        )
        .await;
        let body: Value = http
            .get(format!("{base}/api/account/status"))
            .bearer_auth("tok")
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(body["authenticated"], true);
        assert_eq!(body["authGateRequired"], true);
        handle.abort();

        let (base_bypass, handle_bypass) = spawn_guarded_app(
            client_waitlist,
            AccountHttpEnv::for_test(true, false, DEFAULT_LOGIN_URL),
            "tok",
        )
        .await;
        let body: Value = http
            .get(format!("{base_bypass}/api/account/status"))
            .bearer_auth("tok")
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(body["authenticated"], true);
        assert_eq!(body["authGateRequired"], false);
        handle_bypass.abort();

        // 4. Pen Unavailable -> HTTP 503 pen_unavailable when gate enabled, HTTP 200 authGateRequired=false when disabled.
        let client_down = Arc::new(MockPenClient {
            handler: Box::new(|_| {
                Err(PenAccountError::Unavailable(
                    "Pen daemon is not running.".into(),
                ))
            }),
        });
        let (base_down, handle_down) = spawn_guarded_app(
            client_down.clone(),
            AccountHttpEnv::for_test(false, false, DEFAULT_LOGIN_URL),
            "tok",
        )
        .await;
        let resp = http
            .get(format!("{base_down}/api/account/status"))
            .bearer_auth("tok")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::SERVICE_UNAVAILABLE);
        let err_body: Value = resp.json().await.unwrap();
        assert_eq!(err_body["error"], "pen_unavailable");
        handle_down.abort();

        let (base_down_dis, handle_down_dis) = spawn_guarded_app(
            client_down,
            AccountHttpEnv::for_test(true, false, DEFAULT_LOGIN_URL),
            "tok",
        )
        .await;
        let resp = http
            .get(format!("{base_down_dis}/api/account/status"))
            .bearer_auth("tok")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::OK);
        let ok_body: Value = resp.json().await.unwrap();
        assert_eq!(ok_body["authGateRequired"], false);
        handle_down_dis.abort();
    }

    #[tokio::test]
    async fn login_complete_error_does_not_recover_preexisting_account() {
        let client = Arc::new(MockPenClient {
            handler: Box::new(|req| match req.get("op").and_then(Value::as_str) {
                Some("account.status") => Ok(json!({
                    "bound": true,
                    "signedIn": true,
                    "accountId": "acct_A"
                })),
                Some("account.login.complete") => {
                    Err(PenAccountError::Refused("the sign-in was denied".into()))
                }
                _ => Ok(json!({})),
            }),
        });
        let (base, handle) = spawn_guarded_app(
            client,
            AccountHttpEnv::for_test(false, false, DEFAULT_LOGIN_URL),
            "tok",
        )
        .await;
        let resp = http_client()
            .post(format!("{base}/api/account/login/complete"))
            .bearer_auth("tok")
            .header("content-type", "application/json")
            .body(r#"{"provider":"google","deviceCode":"dev_B"}"#)
            .send()
            .await
            .unwrap();
        assert_ne!(resp.status(), reqwest::StatusCode::OK);
        handle.abort();
    }
}
