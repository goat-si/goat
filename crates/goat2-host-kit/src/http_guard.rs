//! 4-layer DNS-rebinding & cross-origin HTTP/WS defense (ADR 0013) plus `/mcp/runtime-challenge`
//! HMAC pre-check and constant-time credential comparison.
//!
//! Every HTTP and WebSocket request entering `goat2-host` passes through three transport-level
//! layers before any route handler or authenticator runs, followed by layer 4 at auth time:
//!
//! 1. **Layer 1 (`Host` allowlist):** Rejects missing, duplicate, malformed, or non-allowlisted
//!    `Host` headers (as well as mismatched request-URI authorities and mismatched ports when a
//!    bound port is configured). `X-Forwarded-Host` is never trusted. Stops DNS-rebinding attacks
//!    where an attacker domain resolves to `127.0.0.1` and appears same-origin to the browser.
//! 2. **Layer 2 (`Origin` validation):** Rejects duplicate, malformed, or `"null"` origins and any
//!    `Origin` not in the exact allowlist (desktop renderer schemes `goat2://app` /
//!    `goat2-dev://app`, exact same-origin loopback, and explicitly configured dev origins). On
//!    `/mcp` and `/mcp/runtime-challenge`, any `Origin` header is rejected fail-closed (local
//!    agents are non-browser clients; matches `rmcp`'s `enforce_origin_validation`). Non-browser
//!    loopback clients with no `Origin` (and no cross-site `Sec-Fetch-Site`) continue to pass.
//! 3. **Layer 3 (`Sec-Fetch-Site` check):** Rejects duplicate, unknown, or cross-site/same-site
//!    browser requests fail-closed, with two explicit narrow exceptions required by the real
//!    Electron/dev desktop shell:
//!    - Requests whose `Origin` header is present and passed Layer 2's strict allowlist (browsers
//!      cannot forge `Origin`, and Electron's `goat2://app` / Vite's `localhost:5733` send
//!      `Sec-Fetch-Site: cross-site` or `same-site` toward `127.0.0.1:<port>`).
//!    - Read-only `GET`/`HEAD` requests to `/api/assets/...` with no `Origin` header (capability-URL
//!      `<img>`/`<video>`/`<iframe>` loads from the desktop renderer; Layer 1 `Host` and the
//!      unguessable URL token still apply).
//! 4. **Layer 4 (Constant-time auth + `/mcp/runtime-challenge` HMAC pre-check):**
//!    - Length-hiding constant-time comparison via per-process keyed `HMAC-SHA256` (`Mac::verify_slice`
//!      uses `subtle::ConstantTimeEq` internally).
//!    - Single-use, short-lived, token-bound, method+path-bound HMAC-SHA256 challenge-response on
//!      `POST /mcp/runtime-challenge` and `POST /mcp`. Non-breaking for existing local MCP clients
//!      when challenge headers are omitted (unless strict mode is enabled via
//!      `GOAT2_REQUIRE_MCP_CHALLENGE=1`), and strictly enforced fail-closed whenever any challenge
//!      header is supplied.

use std::collections::{HashMap, HashSet};
use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::extract::State;
use axum::http::header::{CACHE_CONTROL, HOST, ORIGIN, PRAGMA, UPGRADE};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, Request, StatusCode, Uri};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use hmac::{Hmac, Mac};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::Sha256;

mod challenge;
pub use challenge::{
    ChallengeError, ChallengePrecheckError, McpChallengeStore, RuntimeChallenge,
    challenge_required_response, compute_runtime_challenge_mac,
};

type HmacSha256 = Hmac<Sha256>;

/// Default loopback hostnames allowed in the `Host` header.
pub const DEFAULT_ALLOWED_HOSTS: &[&str] = &["127.0.0.1", "localhost", "::1"];

/// Exact Electron desktop renderer origins (see `apps/desktop/src/electron/ElectronProtocol.ts`).
/// `goat2-nightly://app` is GOAT 2 (Nightly), which runs beside the Dev app (apps/desktop/src/app/desktopChannel.ts).
pub const DESKTOP_RENDERER_ORIGINS: &[&str] =
    &["goat2://app", "goat2-dev://app", "goat2-nightly://app"];

/// Default GOAT 2 Vite dev server origins (see `apps/web/vite.config.ts`, port 5733).
pub const DEFAULT_DEV_ORIGINS: &[&str] = &[
    "http://localhost:5733",
    "http://127.0.0.1:5733",
    "http://[::1]:5733",
];

/// Route path for issuing single-use MCP runtime HMAC challenges.
pub const MCP_RUNTIME_CHALLENGE_PATH: &str = "/mcp/runtime-challenge";

/// Request header carrying the issued runtime challenge identifier.
pub const HEADER_CHALLENGE_ID: &str = "x-goat-runtime-challenge-id";

/// Request header carrying the hex-encoded HMAC-SHA256 proof for the runtime challenge.
pub const HEADER_CHALLENGE_MAC: &str = "x-goat-runtime-challenge-mac";

/// Response header advertising that a runtime challenge is required in strict mode.
pub const HEADER_CHALLENGE_REQUIRED: &str = "x-goat-challenge-required";

/// Algorithm identifier advertised by `/mcp/runtime-challenge`.
pub const CHALLENGE_ALGORITHM: &str = "hmac-sha256";

/// Domain separator included in every runtime challenge HMAC message.
pub const CHALLENGE_DOMAIN: &str = "goat2-mcp-challenge-v1";

/// Default monotonic TTL of an issued runtime challenge.
pub const DEFAULT_CHALLENGE_TTL: Duration = Duration::from_secs(30);

/// Maximum number of pending runtime challenges kept in memory per host.
pub const MAX_PENDING_CHALLENGES: usize = 1024;

/// Env var for adding exact extra `Host` allowlist entries (comma-separated, no wildcards).
pub const ALLOWED_HOSTS_ENV: &str = "GOAT2_ALLOWED_HOSTS";

/// Env var for adding exact extra browser `Origin` allowlist entries (comma-separated).
pub const DEV_ALLOWED_ORIGINS_ENV: &str = "GOAT2_DEV_ALLOWED_ORIGINS";

/// Env var naming the unpacked desktop dev web URL (`apps/desktop/src/main.ts`).
pub const WEB_URL_ENV: &str = "GOAT2_WEB_URL";

/// Env var enabling strict mode where `/mcp` requires a runtime challenge on every request.
pub const REQUIRE_MCP_CHALLENGE_ENV: &str = "GOAT2_REQUIRE_MCP_CHALLENGE";

/// Constant-time, length-hiding byte-slice equality.
///
/// Uses an ephemeral per-process 256-bit key with `HMAC-SHA256` and `Mac::verify_slice`
/// (`subtle::ConstantTimeEq`) so neither content nor slice length leaks through timing.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    static PROCESS_KEY: OnceLock<[u8; 32]> = OnceLock::new();
    let key = PROCESS_KEY.get_or_init(|| {
        let mut bytes = [0u8; 32];
        rand::rng().fill_bytes(&mut bytes);
        bytes
    });
    let mut mac_a = HmacSha256::new_from_slice(key).expect("HMAC accepts 32-byte key");
    mac_a.update(a);
    let tag_a = mac_a.finalize().into_bytes();

    let mut mac_b = HmacSha256::new_from_slice(key).expect("HMAC accepts 32-byte key");
    mac_b.update(b);
    let tag_matches = mac_b.verify_slice(&tag_a).is_ok();
    // Both lengths must also match; computed without short-circuiting the HMAC comparison above.
    tag_matches & (a.len() == b.len())
}

/// Constant-time credential comparison that also rejects empty credentials.
pub fn constant_time_token_eq(presented: &str, expected: &str) -> bool {
    if presented.is_empty() || expected.is_empty() {
        return false;
    }
    constant_time_eq(presented.as_bytes(), expected.as_bytes())
}

/// Why a request was rejected by the HTTP guard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuardRejection {
    MissingHost,
    DuplicateHost,
    InvalidHost,
    HostNotAllowed,
    HostPortMismatch,
    UriAuthorityMismatch,
    DuplicateOrigin,
    InvalidOrigin,
    OriginNotAllowed,
    DuplicateSecFetchSite,
    InvalidSecFetchSite,
    CrossSiteRejected,
    SameSiteRejected,
    FetchMetadataRejected,
}

impl GuardRejection {
    /// Stable, low-cardinality machine reason (never echoes untrusted header values).
    pub fn reason(self) -> &'static str {
        match self {
            Self::MissingHost => "missing_host",
            Self::DuplicateHost => "duplicate_host",
            Self::InvalidHost => "invalid_host",
            Self::HostNotAllowed => "host_not_allowed",
            Self::HostPortMismatch => "host_port_mismatch",
            Self::UriAuthorityMismatch => "uri_authority_mismatch",
            Self::DuplicateOrigin => "duplicate_origin",
            Self::InvalidOrigin => "invalid_origin",
            Self::OriginNotAllowed => "origin_not_allowed",
            Self::DuplicateSecFetchSite => "duplicate_sec_fetch_site",
            Self::InvalidSecFetchSite => "invalid_sec_fetch_site",
            Self::CrossSiteRejected => "cross_site_rejected",
            Self::SameSiteRejected => "same_site_rejected",
            Self::FetchMetadataRejected => "fetch_metadata_rejected",
        }
    }

    pub fn into_response(self) -> Response {
        guard_error_response(StatusCode::FORBIDDEN, "forbidden", self.reason())
    }
}

fn guard_error_response(status: StatusCode, error: &'static str, reason: &'static str) -> Response {
    let mut response = (
        status,
        axum::Json(json!({
            "error": error,
            "reason": reason,
        })),
    )
        .into_response();
    let headers = response.headers_mut();
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(PRAGMA, HeaderValue::from_static("no-cache"));
    headers.insert(
        HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
    response
}

/// Configuration for the 4-layer HTTP/WS guard.
#[derive(Debug, Clone)]
pub struct HttpGuardConfig {
    /// Bound port of this host listener, if known.
    /// When `Some(port)`, any explicit port in `Host` must equal `port`, and exact loopback
    /// `http://<allowed_host>:<port>` origins are treated as same-origin.
    pub bound_port: Option<u16>,
    /// Canonical lowercase allowed hostnames / IP literals (IPv6 unbracketed, e.g. `::1`).
    pub allowed_hosts: HashSet<String>,
    /// Exact canonical allowed browser `Origin` values (e.g. `goat2://app`).
    pub allowed_origins: HashSet<String>,
    /// When true, `/mcp` requires valid runtime-challenge HMAC headers on every call.
    /// When false (default), omitted challenge headers remain non-breaking for existing local
    /// MCP clients, while any supplied challenge header is still verified fail-closed.
    pub require_mcp_runtime_challenge: bool,
    /// Monotonic TTL for issued `/mcp/runtime-challenge` entries.
    pub challenge_ttl: Duration,
    /// Upper bound on pending in-memory challenges.
    pub max_challenges: usize,
}

impl HttpGuardConfig {
    /// Build a server configuration for `bound_port`, incorporating desktop origins, debug dev
    /// origins, and validated environment overrides (`GOAT2_ALLOWED_HOSTS`,
    /// `GOAT2_DEV_ALLOWED_ORIGINS`, `GOAT2_WEB_URL`, `GOAT2_REQUIRE_MCP_CHALLENGE`).
    pub fn for_server(bound_port: Option<u16>) -> Self {
        let mut cfg = Self::base(bound_port, cfg!(debug_assertions));
        cfg.apply_env();
        cfg
    }

    /// Deterministic base configuration without reading process environment variables (useful for
    /// unit and integration tests).
    pub fn base(bound_port: Option<u16>, include_default_dev_origins: bool) -> Self {
        let allowed_hosts = DEFAULT_ALLOWED_HOSTS
            .iter()
            .map(|h| (*h).to_owned())
            .collect();
        let mut allowed_origins: HashSet<String> = DESKTOP_RENDERER_ORIGINS
            .iter()
            .map(|o| (*o).to_owned())
            .collect();
        if include_default_dev_origins {
            allowed_origins.extend(DEFAULT_DEV_ORIGINS.iter().map(|o| (*o).to_owned()));
        }
        Self {
            bound_port,
            allowed_hosts,
            allowed_origins,
            require_mcp_runtime_challenge: false,
            challenge_ttl: DEFAULT_CHALLENGE_TTL,
            max_challenges: MAX_PENDING_CHALLENGES,
        }
    }

    /// Add one exact hostname or IP literal to the `Host` allowlist if valid.
    pub fn allow_host(&mut self, raw: &str) -> Result<(), &'static str> {
        let (host, port) = parse_host_header(raw)?;
        if port.is_some() {
            return Err("allowed host entry must not include a port");
        }
        self.allowed_hosts.insert(host);
        Ok(())
    }

    /// Add one exact browser origin to the `Origin` allowlist if valid.
    pub fn allow_origin(&mut self, raw: &str) -> Result<(), &'static str> {
        let canonical = parse_canonical_origin(raw)?;
        self.allowed_origins.insert(canonical);
        Ok(())
    }

    fn apply_env(&mut self) {
        let allowed_hosts = std::env::var(ALLOWED_HOSTS_ENV).ok();
        let dev_origins = std::env::var(DEV_ALLOWED_ORIGINS_ENV).ok();
        let web_url = std::env::var(WEB_URL_ENV).ok();
        self.apply_env_values(
            cfg!(debug_assertions),
            allowed_hosts.as_deref(),
            dev_origins.as_deref(),
            web_url.as_deref(),
            require_mcp_challenge_from_env(),
        );
    }

    pub fn apply_env_values(
        &mut self,
        allow_dev_env_origins: bool,
        allowed_hosts_env: Option<&str>,
        dev_allowed_origins_env: Option<&str>,
        web_url_env: Option<&str>,
        require_mcp_challenge: bool,
    ) {
        if let Some(raw) = allowed_hosts_env {
            for entry in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                if let Err(why) = self.allow_host(entry) {
                    tracing::warn!(%why, "ignoring invalid GOAT2_ALLOWED_HOSTS entry");
                }
            }
        }
        if let Some(raw) = dev_allowed_origins_env
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if !allow_dev_env_origins {
                tracing::warn!(
                    "{DEV_ALLOWED_ORIGINS_ENV} is set and ignored: only a debug build accepts dev origin overrides"
                );
            } else {
                for entry in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                    if let Err(why) = self.allow_origin(entry) {
                        tracing::warn!(%why, "ignoring invalid GOAT2_DEV_ALLOWED_ORIGINS entry");
                    }
                }
            }
        }
        if let Some(raw) = web_url_env.map(str::trim).filter(|s| !s.is_empty()) {
            if !allow_dev_env_origins {
                tracing::warn!(
                    "{WEB_URL_ENV} is set and ignored: only a debug build accepts dev origin overrides"
                );
            } else if let Some(origin) = extract_loopback_http_origin(raw) {
                self.allowed_origins.insert(origin);
            }
        }
        self.require_mcp_runtime_challenge = require_mcp_challenge;
    }
}

/// Read `GOAT2_REQUIRE_MCP_CHALLENGE` (`"1"` or `"true"` enables strict challenge requirement).
pub fn require_mcp_challenge_from_env() -> bool {
    std::env::var(REQUIRE_MCP_CHALLENGE_ENV)
        .ok()
        .is_some_and(|v| matches!(v.trim(), "1" | "true" | "TRUE"))
}

/// Shared runtime state for the HTTP/WS guard and MCP challenge store.
#[derive(Clone)]
pub struct HttpGuard {
    config: Arc<HttpGuardConfig>,
    challenges: Arc<McpChallengeStore>,
}

impl HttpGuard {
    pub fn new(config: HttpGuardConfig) -> Self {
        let challenges = Arc::new(McpChallengeStore::with_limits(
            config.challenge_ttl,
            config.max_challenges,
        ));
        Self {
            config: Arc::new(config),
            challenges,
        }
    }

    pub fn for_server(bound_port: u16) -> Self {
        Self::new(HttpGuardConfig::for_server(Some(bound_port)))
    }

    pub fn config(&self) -> &HttpGuardConfig {
        &self.config
    }

    pub fn challenges(&self) -> Arc<McpChallengeStore> {
        self.challenges.clone()
    }

    /// Returns the validated `Origin` header value iff `headers` carries a single valid `Origin`
    /// permitted by this guard's exact allowlist (desktop renderer schemes, configured dev
    /// origins, or loopback hosts on the bound port). Returns `None` for missing, duplicate,
    /// malformed, or untrusted origins so CORS responses never echo arbitrary origins.
    pub fn allowed_origin_header(&self, headers: &HeaderMap) -> Option<HeaderValue> {
        let mut origins = headers.get_all(ORIGIN).iter();
        let raw_value = origins.next()?;
        if origins.next().is_some() {
            return None;
        }
        let raw_str = raw_value.to_str().ok()?;
        let canonical = parse_canonical_origin(raw_str).ok()?;
        let allowed = self.config.allowed_origins.contains(&canonical)
            || self.config.bound_port.is_some_and(|port| {
                self.config
                    .allowed_hosts
                    .iter()
                    .any(|h| format_origin("http", h, Some(port)) == canonical)
            });
        allowed.then(|| raw_value.clone())
    }

    /// Evaluate Layers 1, 2, and 3 against an incoming HTTP/WS request head.
    pub fn check_request(
        &self,
        method: &Method,
        uri: &Uri,
        headers: &HeaderMap,
    ) -> Result<(), GuardRejection> {
        // Layer 1: strict Host allowlist + URI authority consistency.
        let validated_host = check_host_layer(uri, headers, &self.config)?;

        let path = uri.path();
        let is_mcp = is_mcp_path(path);
        let is_ws = is_ws_request(path, headers);
        let is_mutating = is_mutating_method(method);
        let is_asset_read = is_asset_read_request(method, path);
        let is_oauth_callback_nav = is_oauth_callback_navigation(method, path, headers);

        // Layer 2: strict Origin validation.
        let trusted_origin_present =
            check_origin_layer(headers, &validated_host, is_mcp, &self.config)?;

        // Layer 3: Sec-Fetch-Site check.
        check_sec_fetch_site_layer(
            headers,
            trusted_origin_present,
            is_mcp,
            is_ws,
            is_mutating,
            is_asset_read,
            is_oauth_callback_nav,
        )?;

        Ok(())
    }
}

/// Closed route-label classifier for guard rejection logs.
///
/// Always returns a static bucket string so token-bearing paths such as
/// `/api/assets/{token}/{name}` or `/api/attachments/upload/{token}` (and arbitrary untrusted
/// request paths) never leak secrets into host logs.
pub fn log_route_label(path: &str) -> &'static str {
    match path {
        "/health" => "/health",
        "/ws" => "/ws",
        "/ws/control/media" => "/ws/control/media",
        "/mcp" => "/mcp",
        MCP_RUNTIME_CHALLENGE_PATH => MCP_RUNTIME_CHALLENGE_PATH,
        crate::auth::ws_ticket::WS_TICKET_PATH => crate::auth::ws_ticket::WS_TICKET_PATH,
        "/lifecycle" => "/lifecycle",
        "/lifecycle/detach" => "/lifecycle/detach",
        "/lifecycle/stop" => "/lifecycle/stop",
        "/lifecycle/stop-if-owned" => "/lifecycle/stop-if-owned",
        "/lifecycle/stop-if-idle" => "/lifecycle/stop-if-idle",
        "/lifecycle/cua/session-lock" => "/lifecycle/cua/session-lock",
        "/lifecycle/cua/invalidate-readiness" => "/lifecycle/cua/invalidate-readiness",
        "/lifecycle/cua/emergency-stop" => "/lifecycle/cua/emergency-stop",
        "/lifecycle/cua/status" => "/lifecycle/cua/status",
        "/lifecycle/cua/events" => "/lifecycle/cua/events",
        "/lifecycle/cua/permissions" => "/lifecycle/cua/permissions",
        "/debug/mesh" => "/debug/mesh",
        "/debug/overflow" => "/debug/overflow",
        "/debug/mesh/remove" => "/debug/mesh/remove",
        OAUTH_CALLBACK_PATH => OAUTH_CALLBACK_PATH,
        CHANNEL_OAUTH_CALLBACK_PATH => CHANNEL_OAUTH_CALLBACK_PATH,
        goat2_contracts::MCP_OAUTH_CALLBACK_PATH => goat2_contracts::MCP_OAUTH_CALLBACK_PATH,
        _ if path == "/ws/speech" || path.starts_with("/ws/speech/") => "/ws/speech/<session>",
        _ if path == "/api/assets" || path.starts_with("/api/assets/") => "/api/assets/<redacted>",
        _ if path == "/api/media-gen/file" || path.starts_with("/api/media-gen/file/") => {
            "/api/media-gen/file/<redacted>"
        }
        _ if path == "/api/bots/avatars" || path.starts_with("/api/bots/avatars/") => {
            "/api/bots/avatars/<redacted>"
        }
        _ if path == "/api/attachments/upload" || path.starts_with("/api/attachments/upload/") => {
            "/api/attachments/upload/<redacted>"
        }
        _ if path == "/api/device-hub" || path.starts_with("/api/device-hub/") => {
            "/api/device-hub/<redacted>"
        }
        _ if path == "/api/device" || path.starts_with("/api/device/") => "/api/device/<redacted>",
        _ if path.starts_with("/api/") => "/api/<redacted>",
        _ if path.starts_with("/mcp/") => "/mcp/<other>",
        _ if path.starts_with("/lifecycle/") => "/lifecycle/<other>",
        _ if path.starts_with("/debug/") => "/debug/<other>",
        _ => "<other>",
    }
}

/// Axum middleware function enforcing Layers 1–3 before any route handler runs.
pub async fn middleware(
    State(guard): State<HttpGuard>,
    req: Request<Body>,
    next: Next,
) -> Response {
    if let Err(rejection) = guard.check_request(req.method(), req.uri(), req.headers()) {
        tracing::warn!(
            reason = rejection.reason(),
            method = %req.method(),
            route = log_route_label(req.uri().path()),
            "http_guard rejected request"
        );
        return rejection.into_response();
    }
    next.run(req).await
}

/// Validated canonical `Host` header value.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ValidatedHost {
    /// Canonical lowercase host (IPv6 unbracketed, e.g. `::1`).
    host: String,
    port: Option<u16>,
}

impl ValidatedHost {
    fn same_http_origin(&self, bound_port: Option<u16>) -> Option<String> {
        let port = bound_port.or(self.port)?;
        Some(format_origin("http", &self.host, Some(port)))
    }
}

fn check_host_layer(
    uri: &Uri,
    headers: &HeaderMap,
    config: &HttpGuardConfig,
) -> Result<ValidatedHost, GuardRejection> {
    let mut host_values = headers.get_all(HOST).iter();
    let Some(raw_value) = host_values.next() else {
        return Err(GuardRejection::MissingHost);
    };
    if host_values.next().is_some() {
        return Err(GuardRejection::DuplicateHost);
    }
    let raw_str = raw_value
        .to_str()
        .map_err(|_| GuardRejection::InvalidHost)?;
    let (host, port) = parse_host_header(raw_str).map_err(|_| GuardRejection::InvalidHost)?;
    if !config.allowed_hosts.contains(&host) {
        return Err(GuardRejection::HostNotAllowed);
    }
    if let (Some(expected), Some(actual)) = (config.bound_port, port)
        && actual != expected
    {
        return Err(GuardRejection::HostPortMismatch);
    }

    // Reject HTTP/1.1 absolute-form URI authority mismatches against the Host header.
    if let Some(authority) = uri.authority() {
        let (uri_host, uri_port) = parse_host_header(authority.as_str())
            .map_err(|_| GuardRejection::UriAuthorityMismatch)?;
        if !config.allowed_hosts.contains(&uri_host) || uri_host != host {
            return Err(GuardRejection::UriAuthorityMismatch);
        }
        if let (Some(expected), Some(actual)) = (config.bound_port, uri_port)
            && actual != expected
        {
            return Err(GuardRejection::UriAuthorityMismatch);
        }
        if let (Some(hp), Some(up)) = (port, uri_port)
            && hp != up
        {
            return Err(GuardRejection::UriAuthorityMismatch);
        }
    }

    Ok(ValidatedHost { host, port })
}

fn check_origin_layer(
    headers: &HeaderMap,
    validated_host: &ValidatedHost,
    is_mcp: bool,
    config: &HttpGuardConfig,
) -> Result<bool, GuardRejection> {
    let mut origins = headers.get_all(ORIGIN).iter();
    let Some(raw_value) = origins.next() else {
        return Ok(false);
    };
    if origins.next().is_some() {
        return Err(GuardRejection::DuplicateOrigin);
    }
    // MCP endpoints are strictly non-browser loopback surfaces (matches rmcp's
    // `enforce_origin_validation` with empty allowlist). Reject any Origin header fail-closed.
    if is_mcp {
        return Err(GuardRejection::OriginNotAllowed);
    }
    let raw_str = raw_value
        .to_str()
        .map_err(|_| GuardRejection::InvalidOrigin)?;
    let canonical = parse_canonical_origin(raw_str).map_err(|_| GuardRejection::InvalidOrigin)?;

    if config.allowed_origins.contains(&canonical) {
        return Ok(true);
    }

    // Allow exact same-origin loopback requests matching this server's validated host + port.
    if let Some(same_origin) = validated_host.same_http_origin(config.bound_port)
        && canonical == same_origin
    {
        return Ok(true);
    }

    // Also allow any other allowed loopback hostname on the exact bound port (e.g., Host is
    // 127.0.0.1:<port> and Origin is http://localhost:<port> or vice versa on the SAME port).
    if let Some(port) = config.bound_port
        && config
            .allowed_hosts
            .iter()
            .any(|h| format_origin("http", h, Some(port)) == canonical)
    {
        return Ok(true);
    }

    Err(GuardRejection::OriginNotAllowed)
}

fn check_sec_fetch_site_layer(
    headers: &HeaderMap,
    trusted_origin_present: bool,
    is_mcp: bool,
    is_ws: bool,
    is_mutating: bool,
    is_asset_read: bool,
    is_oauth_callback_nav: bool,
) -> Result<(), GuardRejection> {
    let header_name = HeaderName::from_static("sec-fetch-site");
    let mut values = headers.get_all(&header_name).iter();
    let Some(raw_value) = values.next() else {
        return Ok(());
    };
    if values.next().is_some() {
        return Err(GuardRejection::DuplicateSecFetchSite);
    }
    let raw_str = raw_value
        .to_str()
        .map_err(|_| GuardRejection::InvalidSecFetchSite)?;
    if !raw_str.is_ascii() || raw_str.bytes().any(|b| b.is_ascii_control()) {
        return Err(GuardRejection::InvalidSecFetchSite);
    }
    let normalized = raw_str.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "same-origin" => {
            // Layer 1 has already guaranteed `Host` is our loopback host, so DNS-rebound domains
            // cannot reach this point.
            Ok(())
        }
        "none" => {
            // Direct user-initiated browser navigation (address bar) is never a mutating request,
            // WebSocket upgrade, or MCP call without a trusted Origin.
            if (is_mutating || is_ws || is_mcp) && !trusted_origin_present {
                return Err(GuardRejection::FetchMetadataRejected);
            }
            Ok(())
        }
        "same-site" => {
            // Another port on localhost/127.0.0.1 sends `same-site` (for example Vite dev at
            // `http://127.0.0.1:5733` -> `http://127.0.0.1:<port>`). Permit ONLY when either:
            // 1. A browser-enforced `Origin` header passed Layer 2's strict allowlist (never MCP),
            // 2. It is a read-only `GET`/`HEAD` capability-token embed on `/api/assets/...` (not WS).
            if trusted_origin_present && !is_mcp {
                return Ok(());
            }
            if (is_asset_read || is_oauth_callback_nav) && !is_ws {
                return Ok(());
            }
            Err(GuardRejection::SameSiteRejected)
        }
        "cross-site" => {
            // Electron's `goat2://app` / `goat2-dev://app` and Vite `localhost:5733` send
            // `Sec-Fetch-Site: cross-site` toward `127.0.0.1:<port>`. Allow ONLY when either:
            // 1. A browser-enforced `Origin` header passed Layer 2's strict allowlist (never MCP),
            // 2. It is a read-only `GET`/`HEAD` capability-token embed on `/api/assets/...` (not WS),
            // 3. It is a top-level document navigation (`navigate` + `document`) to the loopback
            //    OAuth callback `/api/account/oauth/callback` (protected by single-use CSPRNG state).
            if trusted_origin_present && !is_mcp {
                return Ok(());
            }
            if (is_asset_read || is_oauth_callback_nav) && !is_ws {
                return Ok(());
            }
            Err(GuardRejection::CrossSiteRejected)
        }
        _ => Err(GuardRejection::InvalidSecFetchSite),
    }
}

fn is_mcp_path(path: &str) -> bool {
    path == "/mcp" || path.starts_with("/mcp/")
}

/// Parse `/api/device/physical-ios/{udid}/{action}` with a single safe ASCII UDID segment
/// (`1..=64` bytes of `[A-Za-z0-9-]`, containing at least one ASCII alphanumeric char) and no
/// extra path segments. Rejects `..`, `.`, `%2f`/`%2e`/`%5c`, empty segments, and extra slashes.
fn physical_ios_device_action(path: &str) -> Option<&str> {
    let rest = path.strip_prefix("/api/device/physical-ios/")?;
    let (udid, action) = rest.split_once('/')?;
    if udid.is_empty()
        || udid.len() > 64
        || !udid.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        || !udid.bytes().any(|b| b.is_ascii_alphanumeric())
    {
        return None;
    }
    if action.contains('/') {
        return None;
    }
    Some(action)
}

fn is_ws_path(path: &str) -> bool {
    path == "/ws"
        || path == "/ws/control/media"
        || path == "/ws/speech"
        || path.starts_with("/ws/speech/")
        || path == "/api/device-hub/vendor/serve-sim/helper/ws"
        || path == "/api/device-hub/vendor/serve-emu/ws"
        || path == "/api/device-hub/api/devices/ws"
        || matches!(
            physical_ios_device_action(path),
            Some("stream.hevc" | "input")
        )
}

fn is_ws_request(path: &str, headers: &HeaderMap) -> bool {
    if is_ws_path(path) {
        return true;
    }
    headers
        .get_all(UPGRADE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .any(|v| {
            v.split(',')
                .any(|tok| tok.trim().eq_ignore_ascii_case("websocket"))
        })
}

fn is_mutating_method(method: &Method) -> bool {
    !matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS)
}

pub const OAUTH_CALLBACK_PATH: &str = "/api/account/oauth/callback";
pub const CHANNEL_OAUTH_CALLBACK_PATH: &str = "/api/channels/oauth/callback";

fn single_trimmed_ascii_header<'a>(headers: &'a HeaderMap, name: &'static str) -> Option<&'a str> {
    let mut values = headers.get_all(HeaderName::from_static(name)).iter();
    let raw = values.next()?.to_str().ok()?;
    if values.next().is_some() || !raw.is_ascii() || raw.bytes().any(|b| b.is_ascii_control()) {
        return None;
    }
    Some(raw.trim())
}

/// Narrow Fetch-Metadata exception for the top-level browser redirect from the cloud OAuth
/// callback (`https://auth.trygoat.ai/v1/oauth/<provider>/callback` or
/// `https://channels.trygoat.ai/v1/channels/*/oauth/callback`) back to loopback
/// `GET /api/account/oauth/callback?state=<nonce>&handoff=<handoffCode>` or
/// `GET /api/channels/oauth/callback?state=<nonce>&handoff=<handoffCode>`, and from an external
/// MCP server's authorization server back to `GET /api/mcp/oauth/callback?state=..&code=..`
/// (W4-5; single-use state plus PKCE protect it).
///
/// Requires exact `GET`, exact path, `Sec-Fetch-Mode: navigate`, and `Sec-Fetch-Dest: document`,
/// blocking cross-site `fetch`/`XHR`, `<img>`, `<iframe>`, `<script>`, and `POST` probes.
fn is_oauth_callback_navigation(method: &Method, path: &str, headers: &HeaderMap) -> bool {
    if *method != Method::GET
        || (path != OAUTH_CALLBACK_PATH
            && path != CHANNEL_OAUTH_CALLBACK_PATH
            && path != goat2_contracts::MCP_OAUTH_CALLBACK_PATH)
    {
        return false;
    }
    let mode_ok = single_trimmed_ascii_header(headers, "sec-fetch-mode")
        .is_some_and(|v| v.eq_ignore_ascii_case("navigate"));
    let dest_ok = single_trimmed_ascii_header(headers, "sec-fetch-dest")
        .is_some_and(|v| v.eq_ignore_ascii_case("document"));
    mode_ok && dest_ok
}

fn is_asset_read_request(method: &Method, path: &str) -> bool {
    if !matches!(*method, Method::GET | Method::HEAD) {
        return false;
    }
    if physical_ios_device_action(path) == Some("screenshot") {
        return true;
    }
    let media_file = path
        .strip_prefix("/api/media-gen/file/")
        .is_some_and(|token| {
            token.len() == 64
                && token
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        });
    let bot_avatar = path
        .strip_prefix("/api/bots/avatars/")
        .is_some_and(goat2_contracts::bot::is_valid_bot_avatar_filename);
    // The random key in the query opens a theme's picture; the page's own img and CSS send no Origin.
    let theme_background = path
        .strip_prefix("/api/appearance/themes/")
        .and_then(|rest| rest.strip_suffix("/background"))
        .is_some_and(goat2_contracts::is_valid_theme_id);
    if !(media_file || bot_avatar || theme_background || path.starts_with("/api/assets/")
        // GOAT Artifacts P1-C: an artifact frame is an iframe navigation with no Origin; its
        // render token is the capability, as an asset URL's.
        || path.starts_with("/api/artifacts/render/")
        || path.starts_with("/api/device-hub/vendor/serve-sim/")
        || path.starts_with("/api/device-hub/vendor/serve-emu/"))
    {
        return false;
    }
    // Reject path-traversal segments or encoded slashes/dots inside the asset read exception.
    let lower = path.to_ascii_lowercase();
    !path.split('/').any(|seg| seg == ".." || seg == ".")
        && !lower.contains("%2e")
        && !lower.contains("%2f")
        && !lower.contains("%5c")
}

/// Parse and canonicalize an HTTP `Host` header (or URI authority) strictly.
///
/// Rejects whitespace, control chars, userinfo (`@`), paths/queries/fragments, unbracketed IPv6,
/// trailing dots (`localhost.`), non-canonical IPv4 forms (`0177.0.0.1`, `127.1`, `2130706433`),
/// and invalid/zero/leading-zero ports.
pub fn parse_host_header(raw: &str) -> Result<(String, Option<u16>), &'static str> {
    if raw.is_empty() || raw.len() > 255 {
        return Err("host length out of range");
    }
    if !raw.is_ascii()
        || raw.bytes().any(|b| {
            b.is_ascii_control()
                || b.is_ascii_whitespace()
                || matches!(b, b'/' | b'?' | b'#' | b'@' | b'\\' | b',')
        })
    {
        return Err("host contains disallowed characters");
    }

    if let Some(rest) = raw.strip_prefix('[') {
        let Some((addr_str, tail)) = rest.split_once(']') else {
            return Err("unclosed IPv6 bracket");
        };
        let ip: Ipv6Addr = addr_str.parse().map_err(|_| "invalid IPv6 literal")?;
        let port = if tail.is_empty() {
            None
        } else if let Some(port_str) = tail.strip_prefix(':') {
            Some(parse_strict_port(port_str)?)
        } else {
            return Err("unexpected characters after IPv6 literal");
        };
        return Ok((ip.to_string(), port));
    }

    if raw.contains('[') || raw.contains(']') {
        return Err("misplaced bracket in host");
    }

    let (host_part, port) = match raw.split_once(':') {
        Some((h, p)) => {
            if p.contains(':') {
                return Err("unbracketed IPv6 or extra colon");
            }
            (h, Some(parse_strict_port(p)?))
        }
        None => (raw, None),
    };

    if host_part.is_empty()
        || host_part.starts_with('.')
        || host_part.ends_with('.')
        || host_part.contains("..")
    {
        return Err("invalid host label structure");
    }

    let lower = host_part.to_ascii_lowercase();

    // If all characters are digits/dots, enforce strict dotted-quad IPv4 parsing (blocks octal,
    // short IPv4 `127.1`, and integer IPv4 `2130706433`).
    if lower.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        let ip: Ipv4Addr = lower.parse().map_err(|_| "invalid IPv4 literal")?;
        // Reject leading-zero octets like 0127.0.0.1 even if a parser ever accepted them.
        if ip.to_string() != lower {
            return Err("non-canonical IPv4 literal");
        }
        return Ok((lower, port));
    }

    // Strict RFC-style hostname labels: ASCII alphanumeric and interior hyphens only.
    for label in lower.split('.') {
        if label.is_empty()
            || label.len() > 63
            || label.starts_with('-')
            || label.ends_with('-')
            || !label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err("invalid hostname label");
        }
    }

    Ok((lower, port))
}

fn parse_strict_port(port_str: &str) -> Result<u16, &'static str> {
    if port_str.is_empty()
        || port_str.len() > 5
        || port_str.starts_with('0')
        || !port_str.bytes().all(|b| b.is_ascii_digit())
    {
        return Err("invalid port");
    }
    let port: u16 = port_str.parse().map_err(|_| "port out of range")?;
    if port == 0 {
        return Err("port zero not allowed");
    }
    Ok(port)
}

/// Parse and canonicalize an HTTP `Origin` header (`scheme://host[:port]`).
///
/// Rejects `"null"`, paths, trailing slashes, queries, fragments, userinfo, and malformed hosts.
pub fn parse_canonical_origin(raw: &str) -> Result<String, &'static str> {
    if raw.is_empty() || raw.len() > 512 {
        return Err("origin length out of range");
    }
    if !raw.is_ascii()
        || raw
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
    {
        return Err("origin contains disallowed characters");
    }
    if raw.eq_ignore_ascii_case("null") {
        return Err("null origin rejected");
    }
    let Some((scheme_raw, authority)) = raw.split_once("://") else {
        return Err("origin missing scheme separator");
    };
    let mut scheme_bytes = scheme_raw.bytes();
    let Some(first) = scheme_bytes.next() else {
        return Err("empty origin scheme");
    };
    if !first.is_ascii_alphabetic()
        || !scheme_bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
    {
        return Err("invalid origin scheme");
    }
    let scheme = scheme_raw.to_ascii_lowercase();
    let (host, port) = parse_host_header(authority)?;
    let port = match (scheme.as_str(), port) {
        ("http", Some(80)) | ("https", Some(443)) => None,
        (_, p) => p,
    };
    Ok(format_origin(&scheme, &host, port))
}

fn format_origin(scheme: &str, canonical_host: &str, port: Option<u16>) -> String {
    let host_fmt = if canonical_host.contains(':') {
        format!("[{canonical_host}]")
    } else {
        canonical_host.to_owned()
    };
    match port {
        Some(p) => format!("{scheme}://{host_fmt}:{p}"),
        None => format!("{scheme}://{host_fmt}"),
    }
}

/// Extract a canonical loopback `http://` origin from a dev URL such as `GOAT2_WEB_URL`.
fn extract_loopback_http_origin(raw_url: &str) -> Option<String> {
    let parsed = url::Url::parse(raw_url.trim()).ok()?;
    if parsed.scheme() != "http" || !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    let host = parsed.host_str()?;
    let (canonical_host, _) = parse_host_header(host).ok()?;
    if !DEFAULT_ALLOWED_HOSTS.contains(&canonical_host.as_str()) {
        return None;
    }
    let port = parsed.port_or_known_default();
    let port = if port == Some(80) { None } else { port };
    Some(format_origin("http", &canonical_host, port))
}

#[cfg(test)]
mod tests;
