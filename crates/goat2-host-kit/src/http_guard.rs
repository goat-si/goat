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

/// JSON payload returned by `POST /mcp/runtime-challenge`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeChallenge {
    pub challenge_id: String,
    pub nonce: String,
    pub algorithm: String,
    pub issued_at_ms: u64,
    pub expires_at_ms: u64,
    pub ttl_ms: u64,
}

/// Why an `/mcp` runtime challenge verification failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChallengeError {
    MissingChallengeId,
    MissingChallengeMac,
    DuplicateChallengeHeader,
    MalformedHeader,
    UnknownChallenge,
    ExpiredChallenge,
    TokenMismatch,
    InvalidMac,
}

impl ChallengeError {
    pub fn reason(self) -> &'static str {
        match self {
            Self::MissingChallengeId => "missing_challenge_id",
            Self::MissingChallengeMac => "missing_challenge_mac",
            Self::DuplicateChallengeHeader => "duplicate_challenge_header",
            Self::MalformedHeader => "malformed_challenge_header",
            Self::UnknownChallenge => "unknown_or_replayed_challenge",
            Self::ExpiredChallenge => "expired_challenge",
            Self::TokenMismatch => "challenge_token_mismatch",
            Self::InvalidMac => "invalid_challenge_mac",
        }
    }

    pub fn into_response(self) -> Response {
        guard_error_response(
            StatusCode::UNAUTHORIZED,
            "invalid_runtime_challenge",
            self.reason(),
        )
    }
}

/// Failure returned by [`McpChallengeStore::precheck_headers`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChallengePrecheckError {
    Required,
    Invalid(ChallengeError),
}

impl ChallengePrecheckError {
    pub fn into_response(self) -> Response {
        match self {
            Self::Required => challenge_required_response(),
            Self::Invalid(err) => err.into_response(),
        }
    }
}

/// Response returned when strict mode is enabled and `/mcp` received no challenge headers.
pub fn challenge_required_response() -> Response {
    let mut response = (
        StatusCode::UNAUTHORIZED,
        axum::Json(json!({
            "error": "runtime_challenge_required",
            "reason": "runtime_challenge_required",
            "challengeEndpoint": MCP_RUNTIME_CHALLENGE_PATH,
            "algorithm": CHALLENGE_ALGORITHM,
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
    headers.insert(
        HeaderName::from_static(HEADER_CHALLENGE_REQUIRED),
        HeaderValue::from_static(CHALLENGE_ALGORITHM),
    );
    response
}

struct StoredChallenge {
    nonce: String,
    token_fingerprint: [u8; 32],
    issued_at: Instant,
    expires_at: Instant,
}

/// In-memory store for single-use, short-lived `/mcp/runtime-challenge` entries.
///
/// Raw caller tokens are never stored; each challenge records only an ephemeral-keyed HMAC
/// fingerprint of the bearer token that requested it.
pub struct McpChallengeStore {
    server_key: [u8; 32],
    ttl: Duration,
    max_entries: usize,
    entries: Mutex<HashMap<String, StoredChallenge>>,
}

impl std::fmt::Debug for McpChallengeStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpChallengeStore")
            .field("ttl", &self.ttl)
            .field("max_entries", &self.max_entries)
            .finish_non_exhaustive()
    }
}

impl Default for McpChallengeStore {
    fn default() -> Self {
        Self::new()
    }
}

impl McpChallengeStore {
    pub fn new() -> Self {
        Self::with_limits(DEFAULT_CHALLENGE_TTL, MAX_PENDING_CHALLENGES)
    }

    pub fn with_limits(ttl: Duration, max_entries: usize) -> Self {
        let mut server_key = [0u8; 32];
        rand::rng().fill_bytes(&mut server_key);
        Self {
            server_key,
            ttl,
            max_entries: max_entries.max(1),
            entries: Mutex::new(HashMap::new()),
        }
    }

    fn fingerprint(&self, token: &str) -> [u8; 32] {
        let mut mac =
            HmacSha256::new_from_slice(&self.server_key).expect("HMAC accepts 32-byte key");
        mac.update(token.as_bytes());
        mac.finalize().into_bytes().into()
    }

    /// Mint a fresh single-use runtime challenge bound to `token`.
    pub fn issue(&self, token: &str) -> RuntimeChallenge {
        let now = Instant::now();
        let expires_at = now + self.ttl;
        let issued_at_ms = now_unix_ms();
        let ttl_ms = u64::try_from(self.ttl.as_millis()).unwrap_or(u64::MAX);
        let expires_at_ms = issued_at_ms.saturating_add(ttl_ms);

        let challenge_id = random_hex(16);
        let nonce = random_hex(32);
        let token_fingerprint = self.fingerprint(token);

        let mut entries = self.entries.lock().expect("mcp challenges");
        entries.retain(|_, entry| entry.expires_at > now);
        while entries.len() >= self.max_entries {
            let Some(oldest) = entries
                .iter()
                .min_by_key(|(_, entry)| entry.issued_at)
                .map(|(id, _)| id.clone())
            else {
                break;
            };
            entries.remove(&oldest);
        }
        entries.insert(
            challenge_id.clone(),
            StoredChallenge {
                nonce: nonce.clone(),
                token_fingerprint,
                issued_at: now,
                expires_at,
            },
        );
        drop(entries);

        RuntimeChallenge {
            challenge_id,
            nonce,
            algorithm: CHALLENGE_ALGORITHM.to_owned(),
            issued_at_ms,
            expires_at_ms,
            ttl_ms,
        }
    }

    /// Consume and verify a runtime challenge proof in constant time.
    ///
    /// Atomically removes the challenge entry before checking expiry, token binding, and MAC so
    /// neither replay nor repeated guessing against one challenge is possible.
    pub fn verify(
        &self,
        challenge_id: &str,
        presented_mac_hex: &str,
        token: &str,
        method: &str,
        path: &str,
    ) -> Result<(), ChallengeError> {
        if challenge_id.is_empty()
            || challenge_id.len() > 128
            || !challenge_id.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(ChallengeError::MalformedHeader);
        }
        let presented_mac =
            decode_hex_32(presented_mac_hex).ok_or(ChallengeError::MalformedHeader)?;

        // Single-use atomic remove: prevents concurrent replay and online oracle retries.
        let entry = {
            let mut entries = self.entries.lock().expect("mcp challenges");
            entries.remove(challenge_id)
        };
        let Some(entry) = entry else {
            return Err(ChallengeError::UnknownChallenge);
        };

        if Instant::now() > entry.expires_at {
            return Err(ChallengeError::ExpiredChallenge);
        }

        // Verify caller bearer token matches the token that requested this challenge.
        let mut fp_mac =
            HmacSha256::new_from_slice(&self.server_key).expect("HMAC accepts 32-byte key");
        fp_mac.update(token.as_bytes());
        if fp_mac.verify_slice(&entry.token_fingerprint).is_err() {
            return Err(ChallengeError::TokenMismatch);
        }

        // Verify HMAC-SHA256(token, canonical_message) in constant time.
        let mut proof_mac =
            HmacSha256::new_from_slice(token.as_bytes()).map_err(|_| ChallengeError::InvalidMac)?;
        update_challenge_message(&mut proof_mac, challenge_id, &entry.nonce, method, path);
        proof_mac
            .verify_slice(&presented_mac)
            .map_err(|_| ChallengeError::InvalidMac)
    }

    /// Inspect `/mcp` request headers and verify a runtime challenge when present or required.
    ///
    /// - Neither header present + `!require_challenge`: returns `Ok(())` (non-breaking for
    ///   existing local MCP clients).
    /// - Neither header present + `require_challenge`: returns `Err(ChallengePrecheckError::Required)`.
    /// - Either header present: enforces strict single-use HMAC verification fail-closed.
    pub fn precheck_headers(
        &self,
        headers: &HeaderMap,
        token: &str,
        method: &Method,
        path: &str,
        require_challenge: bool,
    ) -> Result<(), ChallengePrecheckError> {
        let id_name = HeaderName::from_static(HEADER_CHALLENGE_ID);
        let mac_name = HeaderName::from_static(HEADER_CHALLENGE_MAC);

        let id_count = headers.get_all(&id_name).iter().count();
        let mac_count = headers.get_all(&mac_name).iter().count();
        if id_count > 1 || mac_count > 1 {
            return Err(ChallengePrecheckError::Invalid(
                ChallengeError::DuplicateChallengeHeader,
            ));
        }
        if id_count == 0 && mac_count == 0 {
            return if require_challenge {
                Err(ChallengePrecheckError::Required)
            } else {
                Ok(())
            };
        }
        let id = headers
            .get(&id_name)
            .ok_or(ChallengePrecheckError::Invalid(
                ChallengeError::MissingChallengeId,
            ))?
            .to_str()
            .map_err(|_| ChallengePrecheckError::Invalid(ChallengeError::MalformedHeader))?
            .trim();
        let mac_hex = headers
            .get(&mac_name)
            .ok_or(ChallengePrecheckError::Invalid(
                ChallengeError::MissingChallengeMac,
            ))?
            .to_str()
            .map_err(|_| ChallengePrecheckError::Invalid(ChallengeError::MalformedHeader))?
            .trim();

        self.verify(id, mac_hex, token, method.as_str(), path)
            .map_err(ChallengePrecheckError::Invalid)
    }
}

/// Compute the lowercase hex HMAC-SHA256 proof for an `/mcp/runtime-challenge` response.
pub fn compute_runtime_challenge_mac(
    token: &str,
    challenge_id: &str,
    nonce: &str,
    method: &str,
    path: &str,
) -> String {
    let mut mac = HmacSha256::new_from_slice(token.as_bytes()).expect("HMAC accepts any key");
    update_challenge_message(&mut mac, challenge_id, nonce, method, path);
    encode_hex(&mac.finalize().into_bytes())
}

fn update_challenge_message(
    mac: &mut HmacSha256,
    challenge_id: &str,
    nonce: &str,
    method: &str,
    path: &str,
) {
    mac.update(CHALLENGE_DOMAIN.as_bytes());
    mac.update(b"\n");
    mac.update(challenge_id.as_bytes());
    mac.update(b"\n");
    mac.update(nonce.as_bytes());
    mac.update(b"\n");
    mac.update(method.to_ascii_uppercase().as_bytes());
    mac.update(b"\n");
    mac.update(path.as_bytes());
}

fn random_hex(num_bytes: usize) -> String {
    let mut bytes = vec![0u8; num_bytes];
    rand::rng().fill_bytes(&mut bytes);
    encode_hex(&bytes)
}

fn encode_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn decode_hex_32(hex: &str) -> Option<[u8; 32]> {
    let bytes = hex.as_bytes();
    if bytes.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, chunk) in bytes.chunks_exact(2).enumerate() {
        let hi = hex_nibble(chunk[0])?;
        let lo = hex_nibble(chunk[1])?;
        out[i] = (hi << 4) | lo;
    }
    Some(out)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_capability_embeds_are_read_only_and_narrow() {
        let guard = HttpGuard::new(HttpGuardConfig::base(Some(3873), true));
        let headers = req_headers(&[("host", "127.0.0.1:3873"), ("sec-fetch-site", "cross-site")]);
        let token = "a".repeat(64);
        let uri: Uri = format!("/api/media-gen/file/{token}").parse().unwrap();
        assert_eq!(guard.check_request(&Method::GET, &uri, &headers), Ok(()));
        assert!(guard.check_request(&Method::POST, &uri, &headers).is_err());
        for path in [
            format!("/api/media-gen/file/{token}/extra"),
            "/api/media-gen/file/short".into(),
            "/api/media-gen/library".into(),
        ] {
            assert!(
                guard
                    .check_request(&Method::GET, &path.parse().unwrap(), &headers)
                    .is_err()
            );
        }
    }

    #[test]
    fn media_file_route_label_never_includes_capability() {
        for path in [
            "/api/media-gen/file",
            "/api/media-gen/file/secret-token",
            "/api/media-gen/file/secret-token/extra",
        ] {
            assert_eq!(log_route_label(path), "/api/media-gen/file/<redacted>");
        }
        assert_eq!(
            log_route_label("/api/media-gen/files/secret"),
            "/api/<redacted>"
        );
    }

    fn req_headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (k, v) in pairs {
            map.append(
                HeaderName::from_bytes(k.as_bytes()).unwrap(),
                HeaderValue::from_str(v).unwrap(),
            );
        }
        map
    }

    #[test]
    fn layer1_host_allowlist_accepts_loopback_and_rejects_dns_rebinding() {
        let guard = HttpGuard::new(HttpGuardConfig::base(Some(3873), true));
        let uri: Uri = "/health".parse().unwrap();

        for valid_host in [
            "127.0.0.1",
            "127.0.0.1:3873",
            "localhost",
            "localhost:3873",
            "LOCALHOST:3873",
            "[::1]",
            "[::1]:3873",
            "[0:0:0:0:0:0:0:1]:3873",
        ] {
            let h = req_headers(&[("host", valid_host)]);
            assert_eq!(
                guard.check_request(&Method::GET, &uri, &h),
                Ok(()),
                "expected valid host {valid_host}"
            );
        }

        // DNS-rebinding & malformed hosts fail closed.
        for bad_host in [
            "evil.com",
            "evil.com:3873",
            "127.0.0.1.evil.com:3873",
            "localhost.evil.com:3873",
            "sub.localhost:3873",
            "localhost.:3873",
            "127.0.0.2:3873",
            "0.0.0.0:3873",
            "[::]:3873",
            "127.1:3873",
            "0177.0.0.1:3873",
            "2130706433:3873",
            "127.0.0.1:9999",
            "127.0.0.1:0",
            "127.0.0.1:03873",
            "::1",
            "127.0.0.1@evil.com",
            "127.0.0.1/path",
            "127.0.0.1 ",
            "",
        ] {
            let h = req_headers(&[("host", bad_host)]);
            assert!(
                guard.check_request(&Method::GET, &uri, &h).is_err(),
                "expected bad host {bad_host:?} to be rejected"
            );
        }

        // Missing Host and duplicate Host headers are rejected.
        assert_eq!(
            guard.check_request(&Method::GET, &uri, &HeaderMap::new()),
            Err(GuardRejection::MissingHost)
        );
        let dup = req_headers(&[("host", "127.0.0.1:3873"), ("host", "evil.com:3873")]);
        assert_eq!(
            guard.check_request(&Method::GET, &uri, &dup),
            Err(GuardRejection::DuplicateHost)
        );

        // X-Forwarded-Host is never trusted to bypass Host check.
        let fwd = req_headers(&[
            ("host", "evil.com:3873"),
            ("x-forwarded-host", "127.0.0.1:3873"),
        ]);
        assert_eq!(
            guard.check_request(&Method::GET, &uri, &fwd),
            Err(GuardRejection::HostNotAllowed)
        );

        // Absolute-form URI authority mismatch is rejected.
        let abs_uri: Uri = "http://evil.com:3873/health".parse().unwrap();
        let good_host = req_headers(&[("host", "127.0.0.1:3873")]);
        assert_eq!(
            guard.check_request(&Method::GET, &abs_uri, &good_host),
            Err(GuardRejection::UriAuthorityMismatch)
        );
    }

    #[test]
    fn layer1_configured_exact_hostname_is_allowed_without_wildcards() {
        let mut cfg = HttpGuardConfig::base(Some(3873), false);
        cfg.allow_host("goat-local.internal").unwrap();
        assert!(cfg.allow_host("*.internal").is_err());
        assert!(cfg.allow_host("goat-local.internal:3873").is_err());
        let guard = HttpGuard::new(cfg);
        let uri: Uri = "/health".parse().unwrap();
        assert_eq!(
            guard.check_request(
                &Method::GET,
                &uri,
                &req_headers(&[("host", "goat-local.internal:3873")])
            ),
            Ok(())
        );
        assert_eq!(
            guard.check_request(
                &Method::GET,
                &uri,
                &req_headers(&[("host", "other.goat-local.internal:3873")])
            ),
            Err(GuardRejection::HostNotAllowed)
        );
    }

    #[test]
    fn layer2_origin_allows_desktop_dev_and_same_origin_and_rejects_cross_origin() {
        let guard = HttpGuard::new(HttpGuardConfig::base(Some(3873), true));
        let ws_uri: Uri = "/ws?token=abc".parse().unwrap();
        let post_uri: Uri = "/lifecycle/stop".parse().unwrap();
        let mcp_uri: Uri = "/mcp".parse().unwrap();
        let challenge_uri: Uri = MCP_RUNTIME_CHALLENGE_PATH.parse().unwrap();

        // Valid Electron desktop & Vite dev & same-origin origins pass on WS and HTTP mutations.
        for origin in [
            "goat2://app",
            "goat2-dev://app",
            "goat2-nightly://app",
            "http://localhost:5733",
            "http://127.0.0.1:5733",
            "http://[::1]:5733",
            "http://127.0.0.1:3873",
            "http://localhost:3873",
            "http://[::1]:3873",
        ] {
            let ws_h = req_headers(&[
                ("host", "127.0.0.1:3873"),
                ("upgrade", "websocket"),
                ("origin", origin),
                ("sec-fetch-site", "cross-site"),
            ]);
            assert_eq!(
                guard.check_request(&Method::GET, &ws_uri, &ws_h),
                Ok(()),
                "expected origin {origin} allowed on /ws"
            );
            let post_h = req_headers(&[
                ("host", "127.0.0.1:3873"),
                ("origin", origin),
                ("sec-fetch-site", "cross-site"),
            ]);
            assert_eq!(
                guard.check_request(&Method::POST, &post_uri, &post_h),
                Ok(()),
                "expected origin {origin} allowed on POST /lifecycle/stop"
            );
        }

        // Cross-origin, null, other-port localhost, and malformed origins are rejected.
        for bad_origin in [
            "https://evil.example",
            "http://evil.example:3873",
            "http://localhost:3000",
            "http://127.0.0.1:8080",
            "null",
            "NULL",
            "file://",
            "file:///etc/passwd",
            "goat2://evil",
            "goat2://app.evil.com",
            "goat2://app/",
            "goat2://app:80",
            "http://localhost:5733/extra",
            "http://user@localhost:5733",
        ] {
            let ws_h = req_headers(&[
                ("host", "127.0.0.1:3873"),
                ("upgrade", "websocket"),
                ("origin", bad_origin),
            ]);
            assert!(
                guard.check_request(&Method::GET, &ws_uri, &ws_h).is_err(),
                "expected bad origin {bad_origin:?} rejected on /ws"
            );
            let post_h = req_headers(&[("host", "127.0.0.1:3873"), ("origin", bad_origin)]);
            assert!(
                guard
                    .check_request(&Method::POST, &post_uri, &post_h)
                    .is_err(),
                "expected bad origin {bad_origin:?} rejected on POST"
            );
        }

        // Duplicate Origin headers are rejected.
        let dup_origin = req_headers(&[
            ("host", "127.0.0.1:3873"),
            ("origin", "goat2://app"),
            ("origin", "https://evil.example"),
        ]);
        assert_eq!(
            guard.check_request(&Method::POST, &post_uri, &dup_origin),
            Err(GuardRejection::DuplicateOrigin)
        );

        // /mcp and /mcp/runtime-challenge reject ANY Origin header fail-closed.
        for origin in [
            "https://evil.example",
            "goat2://app",
            "http://127.0.0.1:3873",
        ] {
            let h = req_headers(&[("host", "127.0.0.1:3873"), ("origin", origin)]);
            assert_eq!(
                guard.check_request(&Method::POST, &mcp_uri, &h),
                Err(GuardRejection::OriginNotAllowed)
            );
            assert_eq!(
                guard.check_request(&Method::POST, &challenge_uri, &h),
                Err(GuardRejection::OriginNotAllowed)
            );
        }

        // Non-browser loopback clients (no Origin, no Sec-Fetch-Site) pass.
        let non_browser = req_headers(&[("host", "127.0.0.1:3873")]);
        assert_eq!(
            guard.check_request(&Method::GET, &ws_uri, &non_browser),
            Ok(())
        );
        assert_eq!(
            guard.check_request(&Method::POST, &post_uri, &non_browser),
            Ok(())
        );
        assert_eq!(
            guard.check_request(&Method::POST, &mcp_uri, &non_browser),
            Ok(())
        );
    }

    #[test]
    fn layer3_sec_fetch_site_rejects_cross_site_and_untrusted_same_site() {
        let guard = HttpGuard::new(HttpGuardConfig::base(Some(3873), false));
        let health: Uri = "/health".parse().unwrap();
        let ws: Uri = "/ws".parse().unwrap();
        let stop: Uri = "/lifecycle/stop".parse().unwrap();
        let mcp: Uri = "/mcp".parse().unwrap();
        let asset: Uri = "/api/assets/tok123/img.png".parse().unwrap();

        // Cross-site browser requests without a trusted Origin are rejected everywhere except
        // read-only capability-token /api/assets/... embeds.
        for (method, uri) in [
            (Method::GET, &health),
            (Method::GET, &ws),
            (Method::POST, &stop),
            (Method::POST, &mcp),
        ] {
            let h = req_headers(&[("host", "127.0.0.1:3873"), ("sec-fetch-site", "cross-site")]);
            assert_eq!(
                guard.check_request(&method, uri, &h),
                Err(GuardRejection::CrossSiteRejected),
                "expected cross-site rejected for {method} {uri}"
            );
        }

        // Same-site without a trusted Origin (e.g. another localhost port) is rejected.
        let same_site_no_origin =
            req_headers(&[("host", "localhost:3873"), ("sec-fetch-site", "same-site")]);
        assert_eq!(
            guard.check_request(&Method::GET, &ws, &same_site_no_origin),
            Err(GuardRejection::SameSiteRejected)
        );
        assert_eq!(
            guard.check_request(&Method::POST, &stop, &same_site_no_origin),
            Err(GuardRejection::SameSiteRejected)
        );

        // Unknown / duplicate Sec-Fetch-Site fails closed.
        let bogus = req_headers(&[("host", "127.0.0.1:3873"), ("sec-fetch-site", "bogus")]);
        assert_eq!(
            guard.check_request(&Method::GET, &health, &bogus),
            Err(GuardRejection::InvalidSecFetchSite)
        );
        let dup = req_headers(&[
            ("host", "127.0.0.1:3873"),
            ("sec-fetch-site", "same-origin"),
            ("sec-fetch-site", "cross-site"),
        ]);
        assert_eq!(
            guard.check_request(&Method::GET, &health, &dup),
            Err(GuardRejection::DuplicateSecFetchSite)
        );

        // Sec-Fetch-Site: none is allowed for GET /health, rejected for mutating POST / WS without Origin.
        let none_h = req_headers(&[("host", "127.0.0.1:3873"), ("sec-fetch-site", "none")]);
        assert_eq!(guard.check_request(&Method::GET, &health, &none_h), Ok(()));
        assert_eq!(
            guard.check_request(&Method::POST, &stop, &none_h),
            Err(GuardRejection::FetchMetadataRejected)
        );
        assert_eq!(
            guard.check_request(&Method::GET, &ws, &none_h),
            Err(GuardRejection::FetchMetadataRejected)
        );

        // Read-only capability asset embeds (<img>/<iframe> from goat2://app or Vite dev on
        // 127.0.0.1:5733) pass GET /api/assets/ for both cross-site and same-site when Host is
        // valid, while POST or WebSocket upgrade attempts on /api/assets/... are rejected.
        for (sfs, expected_err) in [
            ("cross-site", GuardRejection::CrossSiteRejected),
            ("same-site", GuardRejection::SameSiteRejected),
        ] {
            let asset_h = req_headers(&[("host", "127.0.0.1:3873"), ("sec-fetch-site", sfs)]);
            assert_eq!(guard.check_request(&Method::GET, &asset, &asset_h), Ok(()));
            assert_eq!(
                guard.check_request(&Method::POST, &asset, &asset_h),
                Err(expected_err)
            );
            let ws_on_asset = req_headers(&[
                ("host", "127.0.0.1:3873"),
                ("sec-fetch-site", sfs),
                ("upgrade", "websocket"),
            ]);
            assert_eq!(
                guard.check_request(&Method::GET, &asset, &ws_on_asset),
                Err(expected_err)
            );
        }
    }

    #[test]
    fn layer4_constant_time_eq_and_token_eq() {
        assert!(constant_time_eq(b"secret-token", b"secret-token"));
        assert!(constant_time_eq(b"", b""));
        assert!(!constant_time_eq(b"secret-token", b"secret-tokeN"));
        assert!(!constant_time_eq(b"secret-token", b"secret"));
        assert!(!constant_time_token_eq("", ""));
        assert!(constant_time_token_eq("abc123", "abc123"));
        assert!(!constant_time_token_eq("abc123", "abc124"));
    }

    #[test]
    fn layer4_runtime_challenge_hmac_verifies_once_and_rejects_tampering_replay_expiry_and_wrong_token()
     {
        let store = McpChallengeStore::with_limits(Duration::from_secs(30), 4);
        let token = "mcp-token-alpha";
        let other_token = "mcp-token-beta";

        // Happy path: valid HMAC passes once; replay is rejected.
        let c1 = store.issue(token);
        let mac1 =
            compute_runtime_challenge_mac(token, &c1.challenge_id, &c1.nonce, "POST", "/mcp");
        assert_eq!(
            store.verify(&c1.challenge_id, &mac1, token, "POST", "/mcp"),
            Ok(())
        );
        assert_eq!(
            store.verify(&c1.challenge_id, &mac1, token, "POST", "/mcp"),
            Err(ChallengeError::UnknownChallenge)
        );

        // Wrong token cannot use another token's challenge.
        let c2 = store.issue(token);
        let mac2 =
            compute_runtime_challenge_mac(other_token, &c2.challenge_id, &c2.nonce, "POST", "/mcp");
        assert_eq!(
            store.verify(&c2.challenge_id, &mac2, other_token, "POST", "/mcp"),
            Err(ChallengeError::TokenMismatch)
        );

        // Method or path tampering fails and burns the single-use challenge.
        let c3 = store.issue(token);
        let mac3 =
            compute_runtime_challenge_mac(token, &c3.challenge_id, &c3.nonce, "POST", "/mcp");
        assert_eq!(
            store.verify(&c3.challenge_id, &mac3, token, "DELETE", "/mcp"),
            Err(ChallengeError::InvalidMac)
        );
        assert_eq!(
            store.verify(&c3.challenge_id, &mac3, token, "POST", "/mcp"),
            Err(ChallengeError::UnknownChallenge)
        );

        // Expired challenge is rejected.
        let expiring = McpChallengeStore::with_limits(Duration::from_millis(1), 4);
        let c4 = expiring.issue(token);
        let mac4 =
            compute_runtime_challenge_mac(token, &c4.challenge_id, &c4.nonce, "POST", "/mcp");
        std::thread::sleep(Duration::from_millis(10));
        assert_eq!(
            expiring.verify(&c4.challenge_id, &mac4, token, "POST", "/mcp"),
            Err(ChallengeError::ExpiredChallenge)
        );

        // Bounded store evicts oldest when full.
        let bounded = McpChallengeStore::with_limits(Duration::from_secs(30), 2);
        let a = bounded.issue(token);
        let b = bounded.issue(token);
        let c = bounded.issue(token);
        let mac_a = compute_runtime_challenge_mac(token, &a.challenge_id, &a.nonce, "POST", "/mcp");
        let mac_b = compute_runtime_challenge_mac(token, &b.challenge_id, &b.nonce, "POST", "/mcp");
        let mac_c = compute_runtime_challenge_mac(token, &c.challenge_id, &c.nonce, "POST", "/mcp");
        assert_eq!(
            bounded.verify(&a.challenge_id, &mac_a, token, "POST", "/mcp"),
            Err(ChallengeError::UnknownChallenge)
        );
        assert_eq!(
            bounded.verify(&b.challenge_id, &mac_b, token, "POST", "/mcp"),
            Ok(())
        );
        assert_eq!(
            bounded.verify(&c.challenge_id, &mac_c, token, "POST", "/mcp"),
            Ok(())
        );
    }

    #[test]
    fn layer4_precheck_headers_non_breaking_by_default_and_strict_when_required_or_present() {
        let store = McpChallengeStore::new();
        let token = "mcp-secret";

        // No headers + non-strict -> non-breaking Ok.
        assert!(
            store
                .precheck_headers(&HeaderMap::new(), token, &Method::POST, "/mcp", false)
                .is_ok()
        );

        // No headers + strict -> 401 with X-Goat-Challenge-Required.
        let err = store
            .precheck_headers(&HeaderMap::new(), token, &Method::POST, "/mcp", true)
            .unwrap_err()
            .into_response();
        assert_eq!(err.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(
            err.headers().get(HEADER_CHALLENGE_REQUIRED).unwrap(),
            CHALLENGE_ALGORITHM
        );

        // Partial headers (even in non-strict mode) -> 401 fail-closed.
        let partial = req_headers(&[(HEADER_CHALLENGE_ID, "deadbeef")]);
        assert_eq!(
            store
                .precheck_headers(&partial, token, &Method::POST, "/mcp", false)
                .unwrap_err()
                .into_response()
                .status(),
            StatusCode::UNAUTHORIZED
        );

        // Valid headers pass in both strict and non-strict modes.
        let c = store.issue(token);
        let mac = compute_runtime_challenge_mac(token, &c.challenge_id, &c.nonce, "POST", "/mcp");
        let ok_headers = req_headers(&[
            (HEADER_CHALLENGE_ID, &c.challenge_id),
            (HEADER_CHALLENGE_MAC, &mac),
        ]);
        assert!(
            store
                .precheck_headers(&ok_headers, token, &Method::POST, "/mcp", true)
                .is_ok()
        );
    }

    #[test]
    fn ws_ticket_and_speech_ws_routes_are_labeled_and_guarded() {
        assert_eq!(log_route_label("/auth/ws-ticket"), "/auth/ws-ticket");
        assert_eq!(
            log_route_label("/ws/speech/session-secret-123"),
            "/ws/speech/<session>"
        );
        assert_eq!(log_route_label("/ws/speech"), "/ws/speech/<session>");

        let guard = HttpGuard::new(HttpGuardConfig::base(Some(4242), true));
        let ticket_uri: Uri = "/auth/ws-ticket".parse().unwrap();
        let speech_uri: Uri = "/ws/speech/sess-1".parse().unwrap();

        // OPTIONS /auth/ws-ticket with allowlisted Origin + cross-site / same-site passes.
        for (origin, sfs) in [
            ("goat2://app", "cross-site"),
            ("http://localhost:5733", "cross-site"),
            ("http://127.0.0.1:5733", "same-site"),
        ] {
            let h = req_headers(&[
                ("host", "127.0.0.1:4242"),
                ("origin", origin),
                ("sec-fetch-site", sfs),
            ]);
            assert_eq!(
                guard.check_request(&Method::OPTIONS, &ticket_uri, &h),
                Ok(())
            );
            assert_eq!(guard.check_request(&Method::POST, &ticket_uri, &h), Ok(()));
        }

        // Bad origin on OPTIONS and POST /auth/ws-ticket is rejected fail-closed.
        let bad_origin = req_headers(&[
            ("host", "127.0.0.1:4242"),
            ("origin", "https://evil.example"),
            ("sec-fetch-site", "cross-site"),
        ]);
        assert_eq!(
            guard.check_request(&Method::OPTIONS, &ticket_uri, &bad_origin),
            Err(GuardRejection::OriginNotAllowed)
        );
        assert_eq!(
            guard.check_request(&Method::POST, &ticket_uri, &bad_origin),
            Err(GuardRejection::OriginNotAllowed)
        );

        // POST /auth/ws-ticket with Sec-Fetch-Site: none and no Origin is rejected.
        let sfs_none = req_headers(&[("host", "127.0.0.1:4242"), ("sec-fetch-site", "none")]);
        assert_eq!(
            guard.check_request(&Method::POST, &ticket_uri, &sfs_none),
            Err(GuardRejection::FetchMetadataRejected)
        );

        // /ws/speech/{session_id} is treated as a WebSocket path even without Upgrade header:
        // Sec-Fetch-Site: none without Origin must be rejected.
        assert_eq!(
            guard.check_request(&Method::GET, &speech_uri, &sfs_none),
            Err(GuardRejection::FetchMetadataRejected)
        );
        // Cross-site /ws/speech with allowlisted Origin passes; disallowed Origin is rejected.
        let speech_good = req_headers(&[
            ("host", "127.0.0.1:4242"),
            ("origin", "goat2://app"),
            ("sec-fetch-site", "cross-site"),
            ("upgrade", "websocket"),
        ]);
        assert_eq!(
            guard.check_request(&Method::GET, &speech_uri, &speech_good),
            Ok(())
        );
        let speech_bad = req_headers(&[
            ("host", "127.0.0.1:4242"),
            ("origin", "https://evil.example"),
            ("sec-fetch-site", "cross-site"),
            ("upgrade", "websocket"),
        ]);
        assert_eq!(
            guard.check_request(&Method::GET, &speech_uri, &speech_bad),
            Err(GuardRejection::OriginNotAllowed)
        );
        // Cross-site /ws/speech without Origin is rejected.
        let speech_no_origin =
            req_headers(&[("host", "127.0.0.1:4242"), ("sec-fetch-site", "cross-site")]);
        assert_eq!(
            guard.check_request(&Method::GET, &speech_uri, &speech_no_origin),
            Err(GuardRejection::CrossSiteRejected)
        );
    }

    #[test]
    fn log_route_label_recognizes_lifecycle_cua_routes() {
        for path in [
            "/lifecycle/cua/session-lock",
            "/lifecycle/cua/invalidate-readiness",
            "/lifecycle/cua/emergency-stop",
            "/lifecycle/cua/status",
            "/lifecycle/cua/events",
            "/lifecycle/cua/permissions",
        ] {
            assert_eq!(log_route_label(path), path);
        }
    }

    #[test]
    fn device_hub_routes_redact_logs_guard_ws_and_reject_traversal_and_cross_site_posts() {
        assert_eq!(
            log_route_label("/api/device-hub"),
            "/api/device-hub/<redacted>"
        );
        assert_eq!(
            log_route_label("/api/device-hub/vendor/serve-sim/mjpeg/secret-ticket"),
            "/api/device-hub/<redacted>"
        );
        assert_eq!(log_route_label("/api/device"), "/api/device/<redacted>");
        assert_eq!(
            log_route_label("/api/device/sessions/secret-id"),
            "/api/device/<redacted>"
        );

        let guard = HttpGuard::new(HttpGuardConfig::base(Some(4242), true));
        let helper_ws: Uri = "/api/device-hub/vendor/serve-sim/helper/ws"
            .parse()
            .unwrap();
        let devices_ws: Uri = "/api/device-hub/api/devices/ws".parse().unwrap();
        let mjpeg_uri: Uri = "/api/device-hub/vendor/serve-sim/stream/mjpeg"
            .parse()
            .unwrap();
        let sse_uri: Uri = "/api/device-hub/vendor/serve-sim/events".parse().unwrap();

        // Both device-hub WebSocket paths are detected as WS paths even without Upgrade header:
        // Sec-Fetch-Site: none and cross-site without Origin are rejected, bad Origin rejected,
        // and allowlisted Origin passes.
        let sfs_none = req_headers(&[("host", "127.0.0.1:4242"), ("sec-fetch-site", "none")]);
        let sfs_cross =
            req_headers(&[("host", "127.0.0.1:4242"), ("sec-fetch-site", "cross-site")]);
        let ws_bad_origin = req_headers(&[
            ("host", "127.0.0.1:4242"),
            ("origin", "https://evil.example"),
            ("sec-fetch-site", "cross-site"),
            ("upgrade", "websocket"),
        ]);
        let ws_good_origin = req_headers(&[
            ("host", "127.0.0.1:4242"),
            ("origin", "goat2-dev://app"),
            ("sec-fetch-site", "cross-site"),
            ("upgrade", "websocket"),
        ]);
        for ws_uri in [&helper_ws, &devices_ws] {
            assert!(is_ws_path(ws_uri.path()), "expected WS path for {ws_uri}");
            assert_eq!(
                guard.check_request(&Method::GET, ws_uri, &sfs_none),
                Err(GuardRejection::FetchMetadataRejected)
            );
            assert_eq!(
                guard.check_request(&Method::GET, ws_uri, &sfs_cross),
                Err(GuardRejection::CrossSiteRejected)
            );
            assert_eq!(
                guard.check_request(&Method::GET, ws_uri, &ws_bad_origin),
                Err(GuardRejection::OriginNotAllowed)
            );
            assert_eq!(
                guard.check_request(&Method::GET, ws_uri, &ws_good_origin),
                Ok(())
            );
        }

        // Read-only GET/HEAD serve-sim embeds (<img> MJPEG / EventSource SSE) pass cross-site and
        // same-site without Origin when Host is valid, while POST and WS upgrades are rejected.
        for (sfs, expected_err) in [
            ("cross-site", GuardRejection::CrossSiteRejected),
            ("same-site", GuardRejection::SameSiteRejected),
        ] {
            let h = req_headers(&[("host", "127.0.0.1:4242"), ("sec-fetch-site", sfs)]);
            assert_eq!(guard.check_request(&Method::GET, &mjpeg_uri, &h), Ok(()));
            assert_eq!(guard.check_request(&Method::HEAD, &sse_uri, &h), Ok(()));
            assert_eq!(
                guard.check_request(&Method::POST, &mjpeg_uri, &h),
                Err(expected_err)
            );
            let ws_upgrade = req_headers(&[
                ("host", "127.0.0.1:4242"),
                ("sec-fetch-site", sfs),
                ("upgrade", "websocket"),
            ]);
            assert_eq!(
                guard.check_request(&Method::GET, &mjpeg_uri, &ws_upgrade),
                Err(expected_err)
            );
        }

        // Traversal segments and encoded dots/slashes inside /api/device-hub/vendor/serve-sim/
        // must never bypass the cross-site guard.
        for traversal in [
            "/api/device-hub/vendor/serve-sim/../api/devices",
            "/api/device-hub/vendor/serve-sim/./mjpeg",
            "/api/device-hub/vendor/serve-sim/%2e%2e/api/devices",
            "/api/device-hub/vendor/serve-sim/stream%2fsecret",
            "/api/device-hub/vendor/serve-sim/stream%5csecret",
        ] {
            let uri: Uri = traversal.parse().unwrap();
            assert_eq!(
                guard.check_request(&Method::GET, &uri, &sfs_cross),
                Err(GuardRejection::CrossSiteRejected),
                "traversal path should be rejected: {traversal}"
            );
        }
    }

    #[test]
    fn serve_emu_guard_preserves_websocket_and_asset_boundaries() {
        let guard = HttpGuard::new(HttpGuardConfig::base(Some(4242), true));
        let cross = req_headers(&[("host", "127.0.0.1:4242"), ("sec-fetch-site", "cross-site")]);
        let ws: Uri = "/api/device-hub/vendor/serve-emu/ws".parse().unwrap();
        assert!(is_ws_path(ws.path()));
        assert_eq!(
            guard.check_request(&Method::GET, &ws, &cross),
            Err(GuardRejection::CrossSiteRejected)
        );
        let asset: Uri = "/api/device-hub/vendor/serve-emu/client.js"
            .parse()
            .unwrap();
        for method in [Method::GET, Method::HEAD] {
            assert_eq!(guard.check_request(&method, &asset, &cross), Ok(()));
        }
        assert_eq!(
            guard.check_request(&Method::POST, &asset, &cross),
            Err(GuardRejection::CrossSiteRejected)
        );
        for suffix in ["../secret", "%2e%2e/secret", "foo%2fsecret", "foo%5csecret"] {
            let uri: Uri = format!("/api/device-hub/vendor/serve-emu/{suffix}")
                .parse()
                .unwrap();
            assert_eq!(
                guard.check_request(&Method::GET, &uri, &cross),
                Err(GuardRejection::CrossSiteRejected)
            );
        }
        assert_eq!(
            log_route_label("/api/device-hub/vendor/serve-emu/secret"),
            "/api/device-hub/<redacted>"
        );
    }

    #[test]
    fn physical_ios_guard_allowlists_ws_and_screenshot_and_rejects_traversal() {
        let guard = HttpGuard::new(HttpGuardConfig::base(Some(4242), true));
        let udid = "00008130-001A2B3C4D5E6F7A";
        let stream_uri: Uri = format!("/api/device/physical-ios/{udid}/stream.hevc")
            .parse()
            .unwrap();
        let input_uri: Uri = format!("/api/device/physical-ios/{udid}/input")
            .parse()
            .unwrap();
        let screenshot_uri: Uri = format!("/api/device/physical-ios/{udid}/screenshot")
            .parse()
            .unwrap();

        assert_eq!(log_route_label(stream_uri.path()), "/api/device/<redacted>");
        assert_eq!(log_route_label(input_uri.path()), "/api/device/<redacted>");
        assert_eq!(
            log_route_label(screenshot_uri.path()),
            "/api/device/<redacted>"
        );

        let sfs_none = req_headers(&[("host", "127.0.0.1:4242"), ("sec-fetch-site", "none")]);
        let sfs_cross =
            req_headers(&[("host", "127.0.0.1:4242"), ("sec-fetch-site", "cross-site")]);
        let sfs_same = req_headers(&[("host", "127.0.0.1:4242"), ("sec-fetch-site", "same-site")]);
        let ws_bad_origin = req_headers(&[
            ("host", "127.0.0.1:4242"),
            ("origin", "https://evil.example"),
            ("sec-fetch-site", "cross-site"),
            ("upgrade", "websocket"),
        ]);
        let ws_good_origin = req_headers(&[
            ("host", "127.0.0.1:4242"),
            ("origin", "goat2://app"),
            ("sec-fetch-site", "cross-site"),
            ("upgrade", "websocket"),
        ]);

        // Physical iOS WebSocket routes (`stream.hevc`, `input`) are recognized as WS paths even
        // without an Upgrade header: require allowlisted Origin on cross-site/same-site and reject
        // Sec-Fetch-Site: none without Origin.
        for ws_uri in [&stream_uri, &input_uri] {
            assert!(is_ws_path(ws_uri.path()), "expected WS path for {ws_uri}");
            assert_eq!(
                guard.check_request(&Method::GET, ws_uri, &sfs_none),
                Err(GuardRejection::FetchMetadataRejected)
            );
            assert_eq!(
                guard.check_request(&Method::GET, ws_uri, &sfs_cross),
                Err(GuardRejection::CrossSiteRejected)
            );
            assert_eq!(
                guard.check_request(&Method::GET, ws_uri, &sfs_same),
                Err(GuardRejection::SameSiteRejected)
            );
            assert_eq!(
                guard.check_request(&Method::GET, ws_uri, &ws_bad_origin),
                Err(GuardRejection::OriginNotAllowed)
            );
            assert_eq!(
                guard.check_request(&Method::GET, ws_uri, &ws_good_origin),
                Ok(())
            );
        }

        // Physical iOS screenshot allows read-only GET/HEAD cross-site/same-site embeds without
        // Origin (<img> with wsTicket), while rejecting mutating methods and WS upgrades.
        assert!(!is_ws_path(screenshot_uri.path()));
        for (sfs, expected_err) in [
            ("cross-site", GuardRejection::CrossSiteRejected),
            ("same-site", GuardRejection::SameSiteRejected),
        ] {
            let h = req_headers(&[("host", "127.0.0.1:4242"), ("sec-fetch-site", sfs)]);
            assert_eq!(
                guard.check_request(&Method::GET, &screenshot_uri, &h),
                Ok(())
            );
            assert_eq!(
                guard.check_request(&Method::HEAD, &screenshot_uri, &h),
                Ok(())
            );
            assert_eq!(
                guard.check_request(&Method::POST, &screenshot_uri, &h),
                Err(expected_err)
            );
            let ws_upgrade = req_headers(&[
                ("host", "127.0.0.1:4242"),
                ("sec-fetch-site", sfs),
                ("upgrade", "websocket"),
            ]);
            assert_eq!(
                guard.check_request(&Method::GET, &screenshot_uri, &ws_upgrade),
                Err(expected_err)
            );
        }

        // Non-screenshot physical iOS routes must NOT receive the asset-read exemption.
        for other in [
            "/api/device/physical-ios/devices",
            &format!("/api/device/physical-ios/{udid}/pause"),
            &format!("/api/device/physical-ios/{udid}/resume"),
            &format!("/api/device/physical-ios/{udid}/apps"),
            &format!("/api/device/physical-ios/{udid}/control-mode"),
        ] {
            let uri: Uri = other.parse().unwrap();
            assert!(!is_ws_path(uri.path()), "unexpected WS path: {other}");
            assert_eq!(
                guard.check_request(&Method::GET, &uri, &sfs_cross),
                Err(GuardRejection::CrossSiteRejected),
                "unexpected asset-read allowlist for {other}"
            );
        }

        // Strict single-segment safe UDID validation: reject traversal, percent-encoding,
        // empty/oversized/non-alphanumeric UDIDs, and extra path segments.
        let oversized = format!("/api/device/physical-ios/{}/screenshot", "A".repeat(65));
        for bad in [
            "/api/device/physical-ios/../screenshot",
            "/api/device/physical-ios/./screenshot",
            "/api/device/physical-ios/%2e%2e/screenshot",
            "/api/device/physical-ios/00008130%2fABCD/screenshot",
            "/api/device/physical-ios/00008130%5cABCD/screenshot",
            "/api/device/physical-ios/00008130-ABCD/screenshot/extra",
            "/api/device/physical-ios/a/b/screenshot",
            "/api/device/physical-ios//screenshot",
            "/api/device/physical-ios/---/screenshot",
            oversized.as_str(),
            "/api/device/physical-ios/../stream.hevc",
            "/api/device/physical-ios/00008130%2fABCD/stream.hevc",
            "/api/device/physical-ios/00008130-ABCD/stream.hevc/extra",
            "/api/device/physical-ios/%2e%2e/input",
            "/api/device/physical-ios/00008130-ABCD/input/extra",
        ] {
            let uri: Uri = bad.parse().unwrap();
            assert!(
                !is_ws_path(uri.path()),
                "bad physical-ios path must not match is_ws_path: {bad}"
            );
            assert_eq!(
                guard.check_request(&Method::GET, &uri, &sfs_cross),
                Err(GuardRejection::CrossSiteRejected),
                "bad physical-ios path must be rejected cross-site: {bad}"
            );
        }
    }

    #[test]
    fn mcp_oauth_callback_and_gateway_follow_the_guard_rules() {
        let guard = HttpGuard::for_server(4242);
        let mcp_cb: Uri = "/api/mcp/oauth/callback?state=s&code=c".parse().unwrap();
        assert_eq!(log_route_label(mcp_cb.path()), "/api/mcp/oauth/callback");
        let nav = req_headers(&[
            ("host", "127.0.0.1:4242"),
            ("sec-fetch-site", "cross-site"),
            ("sec-fetch-mode", "navigate"),
            ("sec-fetch-dest", "document"),
        ]);
        assert_eq!(guard.check_request(&Method::GET, &mcp_cb, &nav), Ok(()));
        for (mode, dest) in [
            ("cors", "empty"),
            ("navigate", "iframe"),
            ("no-cors", "image"),
        ] {
            let probe = req_headers(&[
                ("host", "127.0.0.1:4242"),
                ("sec-fetch-site", "cross-site"),
                ("sec-fetch-mode", mode),
                ("sec-fetch-dest", dest),
            ]);
            assert!(
                guard.check_request(&Method::GET, &mcp_cb, &probe).is_err(),
                "{mode}/{dest}"
            );
        }
        assert!(guard.check_request(&Method::POST, &mcp_cb, &nav).is_err());
        // The engine gateway is an MCP path: any Origin is refused before its handler.
        let gw: Uri = "/mcp/gateway/linear".parse().unwrap();
        let browser = req_headers(&[
            ("host", "127.0.0.1:4242"),
            ("origin", "http://127.0.0.1:4242"),
        ]);
        assert_eq!(
            guard.check_request(&Method::POST, &gw, &browser),
            Err(GuardRejection::OriginNotAllowed)
        );
    }

    #[test]
    fn oauth_callback_allows_only_cross_site_top_level_document_navigation() {
        let guard = HttpGuard::for_server(4242);
        let uri: Uri = "/api/account/oauth/callback?state=nonce123&handoff=hand456"
            .parse()
            .unwrap();
        assert_eq!(log_route_label(uri.path()), "/api/account/oauth/callback");

        // Top-level cross-site and same-site document navigation succeeds.
        for sfs in ["cross-site", "same-site"] {
            let nav = req_headers(&[
                ("host", "127.0.0.1:4242"),
                ("sec-fetch-site", sfs),
                ("sec-fetch-mode", "navigate"),
                ("sec-fetch-dest", "document"),
            ]);
            assert_eq!(guard.check_request(&Method::GET, &uri, &nav), Ok(()));
        }

        // Non-navigate modes (fetch/cors/no-cors), non-document dests (image/iframe/empty),
        // missing mode/dest, POST, WS upgrade, untrusted Origin, and sibling paths MUST fail.
        for (method, path, headers, expected) in [
            (
                Method::GET,
                "/api/account/oauth/callback?state=a&handoff=b",
                req_headers(&[
                    ("host", "127.0.0.1:4242"),
                    ("sec-fetch-site", "cross-site"),
                    ("sec-fetch-mode", "cors"),
                    ("sec-fetch-dest", "empty"),
                ]),
                GuardRejection::CrossSiteRejected,
            ),
            (
                Method::GET,
                "/api/account/oauth/callback?state=a&handoff=b",
                req_headers(&[
                    ("host", "127.0.0.1:4242"),
                    ("sec-fetch-site", "cross-site"),
                    ("sec-fetch-mode", "no-cors"),
                    ("sec-fetch-dest", "image"),
                ]),
                GuardRejection::CrossSiteRejected,
            ),
            (
                Method::GET,
                "/api/account/oauth/callback?state=a&handoff=b",
                req_headers(&[
                    ("host", "127.0.0.1:4242"),
                    ("sec-fetch-site", "cross-site"),
                    ("sec-fetch-mode", "navigate"),
                    ("sec-fetch-dest", "iframe"),
                ]),
                GuardRejection::CrossSiteRejected,
            ),
            (
                Method::GET,
                "/api/account/oauth/callback?state=a&handoff=b",
                req_headers(&[("host", "127.0.0.1:4242"), ("sec-fetch-site", "cross-site")]),
                GuardRejection::CrossSiteRejected,
            ),
            (
                Method::POST,
                "/api/account/oauth/callback?state=a&handoff=b",
                req_headers(&[
                    ("host", "127.0.0.1:4242"),
                    ("sec-fetch-site", "cross-site"),
                    ("sec-fetch-mode", "navigate"),
                    ("sec-fetch-dest", "document"),
                ]),
                GuardRejection::CrossSiteRejected,
            ),
            (
                Method::GET,
                "/api/account/oauth/callback?state=a&handoff=b",
                req_headers(&[
                    ("host", "127.0.0.1:4242"),
                    ("sec-fetch-site", "cross-site"),
                    ("sec-fetch-mode", "navigate"),
                    ("sec-fetch-dest", "document"),
                    ("upgrade", "websocket"),
                ]),
                GuardRejection::CrossSiteRejected,
            ),
            (
                Method::GET,
                "/api/account/oauth/callback?state=a&handoff=b",
                req_headers(&[
                    ("host", "127.0.0.1:4242"),
                    ("origin", "https://evil.example"),
                    ("sec-fetch-site", "cross-site"),
                    ("sec-fetch-mode", "navigate"),
                    ("sec-fetch-dest", "document"),
                ]),
                GuardRejection::OriginNotAllowed,
            ),
            (
                Method::GET,
                "/api/account/status",
                req_headers(&[
                    ("host", "127.0.0.1:4242"),
                    ("sec-fetch-site", "cross-site"),
                    ("sec-fetch-mode", "navigate"),
                    ("sec-fetch-dest", "document"),
                ]),
                GuardRejection::CrossSiteRejected,
            ),
        ] {
            let parsed: Uri = path.parse().unwrap();
            assert_eq!(
                guard.check_request(&method, &parsed, &headers),
                Err(expected),
                "expected {expected:?} for {method} {path}"
            );
        }
    }

    #[test]
    fn channel_oauth_callback_allows_only_get_top_level_document_navigation() {
        let guard = HttpGuard::for_server(4242);
        let uri: Uri = "/api/channels/oauth/callback?state=nonce123&handoff=hand456"
            .parse()
            .unwrap();
        assert_eq!(log_route_label(uri.path()), "/api/channels/oauth/callback");

        for sfs in ["cross-site", "same-site"] {
            let nav = req_headers(&[
                ("host", "127.0.0.1:4242"),
                ("sec-fetch-site", sfs),
                ("sec-fetch-mode", "navigate"),
                ("sec-fetch-dest", "document"),
            ]);
            assert_eq!(guard.check_request(&Method::GET, &uri, &nav), Ok(()));
        }

        for (method, headers, expected) in [
            (
                Method::GET,
                req_headers(&[
                    ("host", "127.0.0.1:4242"),
                    ("sec-fetch-site", "cross-site"),
                    ("sec-fetch-mode", "cors"),
                    ("sec-fetch-dest", "empty"),
                ]),
                GuardRejection::CrossSiteRejected,
            ),
            (
                Method::GET,
                req_headers(&[
                    ("host", "127.0.0.1:4242"),
                    ("sec-fetch-site", "cross-site"),
                    ("sec-fetch-mode", "no-cors"),
                    ("sec-fetch-dest", "image"),
                ]),
                GuardRejection::CrossSiteRejected,
            ),
            (
                Method::GET,
                req_headers(&[
                    ("host", "127.0.0.1:4242"),
                    ("sec-fetch-site", "cross-site"),
                    ("sec-fetch-mode", "navigate"),
                    ("sec-fetch-dest", "iframe"),
                ]),
                GuardRejection::CrossSiteRejected,
            ),
            (
                Method::POST,
                req_headers(&[
                    ("host", "127.0.0.1:4242"),
                    ("sec-fetch-site", "cross-site"),
                    ("sec-fetch-mode", "navigate"),
                    ("sec-fetch-dest", "document"),
                ]),
                GuardRejection::CrossSiteRejected,
            ),
        ] {
            assert_eq!(
                guard.check_request(&method, &uri, &headers),
                Err(expected),
                "expected {expected:?} for {method} {uri}"
            );
        }
    }

    /// The page's own img and CSS send no Origin, so a picture must pass without one; nothing beside it may.
    #[test]
    fn theme_backgrounds_load_in_the_desktop_window_and_nothing_beside_them_does() {
        let guard = HttpGuard::for_server(4242);
        let check = |method: Method, uri: &str, site: &str| {
            let headers = req_headers(&[
                ("host", "127.0.0.1:4242"),
                ("sec-fetch-site", site),
                ("sec-fetch-mode", "no-cors"),
                ("sec-fetch-dest", "image"),
            ]);
            guard.check_request(&method, &uri.parse().unwrap(), &headers)
        };
        let picture =
            "/api/appearance/themes/custom-dusk/background?v=0123456789abcdef0123456789abcdef";
        for site in ["cross-site", "same-site"] {
            assert_eq!(check(Method::GET, picture, site), Ok(()));
            assert_eq!(check(Method::HEAD, picture, site), Ok(()));
            for method in [Method::PUT, Method::DELETE, Method::POST] {
                assert!(check(method, picture, site).is_err());
            }
            for other in [
                "/api/appearance/themes/custom-dusk",
                "/api/appearance/themes//background",
                "/api/appearance/themes/a/b/background",
                "/api/appearance/themes/../background",
                "/api/appearance/themes/%2e%2e/background",
                "/api/appearance/themes/custom-dusk/background/x",
                "/api/appearance/themes/open-vsx/search?q=x",
                "/api/appearance/themes/import/vscode",
            ] {
                assert!(check(Method::GET, other, site).is_err(), "{other}");
            }
        }
    }
}
