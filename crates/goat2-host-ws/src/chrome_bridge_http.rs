//! Local-UI and Pen 2 remote HTTP routes for Chrome MV3 Native Messaging Bridge discovery,
//! diagnostics, 1-click install/repair, safe uninstall, and the extension itself as a file
//! (`/api/browser/chrome-bridge/*`).
//!
//! Security & Architecture Invariants:
//! - Mounted inside `goat2_host_ws::auth_routing_router` (+0 lines in `crates/goat2-host/src/`
//!   and +0 lines in `crates/goat2-host-core/src/`) and in `ws::peer` behind
//!   `PeerCapability::ManageSettings` so remote machines run the installer locally over Pen 2.
//! - Constant-time Bearer `ui_token` verification runs BEFORE reading any request body.
//! - Every response carries `Cache-Control: no-store`, `Pragma: no-cache`,
//!   `X-Content-Type-Options: nosniff`, and Origin-matched CORS headers.
//! - `BridgeChannel` is derived server-side from `data_dir` (never browser-chosen).
//! - Refuses overwriting another GOAT install's manifest (`409 owned_by_other_install`) unless
//!   explicitly confirmed via `takeOver: true`; `uninstall` removes only manifests pointing at
//!   this host's wrapper.
//! - Serializes install/uninstall mutations with a router-scoped `tokio::sync::Mutex`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::{RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use goat2_host_screen::chrome_bridge::auth::{parse_extension_origin, validate_extension_id};
use goat2_host_screen::chrome_bridge::broker::ConnectedProfileInfo;
use goat2_host_screen::chrome_bridge::installer::{
    self, BridgeChannel, InstallEnv, InstallOptions, NativeMessagingManifest,
};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::account_http::{json_response, read_bounded_body};
use crate::api::WsHost;
use crate::http_common::{
    ErrorEnvelope, HttpAnswer, HttpSurfaceGuard, Outdated, PeerBody, PeerPolicy, check_bearer_auth,
    error_json, finish_no_store, ok_json, preflight, read_bounded, relay_peer_json,
};
use crate::http_guard::HttpGuard;
use crate::peer_http_proxy::{PeerHttpRequest, extract_remote_machine};

mod extension_package;

const MAX_BODY_BYTES: usize = 16 * 1024;
const MAX_RESPONSE_BYTES: usize = 256 * 1024;
const MAX_BROWSERS_LIST: usize = 32;
const PEER_PROXY_TIMEOUT: Duration = Duration::from_secs(15);

static GLOBAL_INSTALL_LOCK: LazyLock<tokio::sync::Mutex<()>> =
    LazyLock::new(|| tokio::sync::Mutex::new(()));

type EnvFactory = Arc<dyn Fn(&Path) -> Result<InstallEnv, String> + Send + Sync>;

#[derive(Clone)]
struct ChromeBridgeHttpState {
    host: Arc<dyn WsHost>,
    data_dir: PathBuf,
    ui_token: Option<String>,
    http_guard: Option<HttpGuard>,
    is_peer: bool,
    env_factory: EnvFactory,
}

impl HttpSurfaceGuard for ChromeBridgeHttpState {
    const ENVELOPE: ErrorEnvelope = ErrorEnvelope::Nested;
    const UNAUTHORIZED: &'static str = "Invalid or missing authorization token.";
    fn http_guard(&self) -> Option<&HttpGuard> {
        self.http_guard.as_ref()
    }
    fn ui_token(&self) -> Option<&str> {
        self.ui_token.as_deref()
    }
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct InstallRequestBody {
    #[serde(default)]
    extension_id: Option<String>,
    #[serde(default)]
    browsers: Vec<String>,
    #[serde(default)]
    all_browsers: bool,
    #[serde(default)]
    take_over: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChromeBridgeBrowserItem {
    pub browser_id: String,
    pub display_name: String,
    pub detected: bool,
    pub installed: bool,
    pub wrapper_matches: bool,
    pub owned_by_other_install: bool,
    pub needs_repair: bool,
    pub manifest_path: String,
    pub extension_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChromeBridgeProfileItem {
    pub profile_key: String,
    pub profile_label: String,
    pub browser_family: String,
    pub chrome_version: String,
    pub extension_id: String,
    pub extension_version: String,
    pub attached_tab_count: usize,
    /// Whether the person allows file URLs. Absent when the extension did not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_scheme_access: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChromeBridgeDoctorCheckItem {
    pub id: String,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChromeBridgeStatusPayload {
    pub channel: String,
    pub host_name: String,
    pub os: String,
    pub broker_state: String,
    pub wrapper_exists: bool,
    pub wrapper_path: String,
    pub default_extension_id: Option<String>,
    /// The store page of the extension this host allows by default. None for a development build of it.
    #[serde(default)]
    pub chrome_web_store_url: Option<String>,
    pub allowed_extension_ids: Vec<String>,
    pub connected_profiles: Vec<ChromeBridgeProfileItem>,
    pub browsers: Vec<ChromeBridgeBrowserItem>,
    pub doctor_checks: Vec<ChromeBridgeDoctorCheckItem>,
}

/// Build the local-UI `/api/browser/chrome-bridge/*` router mounted in `auth_routing_router`.
pub fn router(
    host: Arc<dyn WsHost>,
    data_dir: PathBuf,
    ui_token: String,
    http_guard: HttpGuard,
) -> Router {
    let factory: EnvFactory = Arc::new(|dir| InstallEnv::from_system(dir.to_path_buf(), None));
    build_router(ChromeBridgeHttpState {
        host,
        data_dir,
        ui_token: Some(ui_token),
        http_guard: Some(http_guard),
        is_peer: false,
        env_factory: factory,
    })
}

/// Build the Pen 2 peer router mounted behind `PeerCapability::ManageSettings`.
pub fn peer_router(host: Arc<dyn WsHost>, data_dir: PathBuf) -> Router {
    let factory: EnvFactory = Arc::new(|dir| InstallEnv::from_system(dir.to_path_buf(), None));
    build_router(ChromeBridgeHttpState {
        host,
        data_dir,
        ui_token: None,
        http_guard: None,
        is_peer: true,
        env_factory: factory,
    })
}

/// Test-only router constructor with an injectable `InstallEnv` factory (isolated inside `TempDir`).
#[cfg(test)]
pub(crate) fn router_with_env(
    host: Arc<dyn WsHost>,
    data_dir: PathBuf,
    ui_token: String,
    http_guard: HttpGuard,
    env_factory: impl Fn(&Path) -> Result<InstallEnv, String> + Send + Sync + 'static,
) -> Router {
    build_router(ChromeBridgeHttpState {
        host,
        data_dir,
        ui_token: Some(ui_token),
        http_guard: Some(http_guard),
        is_peer: false,
        env_factory: Arc::new(env_factory),
    })
}

fn build_router(state: ChromeBridgeHttpState) -> Router {
    Router::new()
        .route(
            "/api/browser/chrome-bridge/status",
            get(get_status).options(preflight_get),
        )
        .route(
            "/api/browser/chrome-bridge/install",
            post(post_install).options(preflight_post),
        )
        .route(
            "/api/browser/chrome-bridge/uninstall",
            post(post_uninstall).options(preflight_post),
        )
        .route(
            "/api/browser/chrome-bridge/download-extension",
            post(extension_package::post_download).options(preflight_post),
        )
        .route(
            "/api/browser/chrome-bridge/extension.zip",
            get(extension_package::get_zip).options(preflight_get),
        )
        .with_state(state)
}

async fn preflight_get(State(state): State<ChromeBridgeHttpState>, headers: HeaderMap) -> Response {
    preflight(
        &state,
        &headers,
        "GET, OPTIONS",
        "Authorization, Content-Type",
    )
}

async fn preflight_post(
    State(state): State<ChromeBridgeHttpState>,
    headers: HeaderMap,
) -> Response {
    preflight(
        &state,
        &headers,
        "POST, OPTIONS",
        "Authorization, Content-Type",
    )
}

fn resolve_remote_machine(
    state: &ChromeBridgeHttpState,
    headers: &HeaderMap,
    query: Option<&str>,
) -> Result<Option<String>, Box<Response>> {
    if state.is_peer {
        return Ok(None);
    }
    match extract_remote_machine(&*state.host, query) {
        Ok(Some((machine_id, _))) => Ok(Some(machine_id)),
        Ok(None) => Ok(None),
        Err(msg) => Err(Box::new(error_json(
            state,
            headers,
            StatusCode::BAD_REQUEST,
            "invalid_request",
            msg,
        ))),
    }
}

/// Another machine's answer, asked with this method, path and JSON body (none for a read).
async fn relay(
    state: &ChromeBridgeHttpState,
    headers: &HeaderMap,
    machine_id: &str,
    (method, path): (&str, &str),
    body: Option<&[u8]>,
    outdated_message: &str,
) -> Response {
    let request = PeerHttpRequest {
        method,
        path_and_query: path,
        content_type: body.map(|_| "application/json"),
        body: body.unwrap_or_default(),
        max_response_bytes: MAX_RESPONSE_BYTES,
        timeout: PEER_PROXY_TIMEOUT,
    };
    relay_request(state, headers, machine_id, request, outdated_message).await
}

async fn relay_request(
    state: &ChromeBridgeHttpState,
    headers: &HeaderMap,
    machine_id: &str,
    request: PeerHttpRequest<'_>,
    outdated_message: &str,
) -> Response {
    let policy = peer_policy(outdated_message);
    relay_peer_json(state, headers, &*state.host, machine_id, request, &policy).await
}

fn peer_policy(outdated_message: &str) -> PeerPolicy<'_> {
    PeerPolicy {
        forbidden: Some("Remote settings management is not permitted on that machine."),
        outdated: Outdated::MissingRoute,
        outdated_message,
        body: PeerBody::Json("The remote machine returned a non-JSON response."),
    }
}

fn redact_home_path(raw: &str, home_dir: &Path) -> String {
    let home = home_dir.to_string_lossy();
    let trimmed_home = home.trim_end_matches(['/', '\\']);
    if !trimmed_home.is_empty()
        && let Some(rest) = raw.strip_prefix(trimmed_home)
    {
        if rest.is_empty() {
            return "~".to_owned();
        }
        if rest.starts_with('/') || rest.starts_with('\\') {
            return format!("~{rest}");
        }
    }
    raw.to_owned()
}

fn broker_state_and_profiles(host: &dyn WsHost) -> (String, Vec<ConnectedProfileInfo>) {
    if let Some(broker) = host.chrome_bridge_broker() {
        return ("running".to_owned(), broker.connected_profiles());
    }
    let disabled = std::env::var("GOAT2_CHROME_BRIDGE")
        .ok()
        .is_some_and(|v| v.trim() == "0" || v.trim().eq_ignore_ascii_case("false"));
    let state = if disabled { "disabled" } else { "unavailable" };
    (state.to_owned(), Vec::new())
}

fn parse_manifest_at(path: &Path) -> Option<NativeMessagingManifest> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<NativeMessagingManifest>(&raw).ok())
}

fn extract_valid_extension_ids(origins: &[String]) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for origin in origins {
        if let Some(id) = parse_extension_origin(origin)
            && !ids.iter().any(|existing| existing == id)
        {
            ids.push(id.to_owned());
        }
    }
    ids
}

fn push_unique_id(out: &mut Vec<String>, id: String) {
    if validate_extension_id(&id) && !out.iter().any(|existing| existing == &id) {
        out.push(id);
    }
}

fn redact_home_in_text(raw: &str, home_dir: &Path) -> String {
    let home = home_dir.to_string_lossy();
    let trimmed_home = home.trim_end_matches(['/', '\\']);
    if trimmed_home.is_empty() {
        raw.to_owned()
    } else {
        raw.replace(trimmed_home, "~")
    }
}

fn collect_owned_and_default_extension_ids(
    env: &InstallEnv,
    channel: BridgeChannel,
    profiles: &[ConnectedProfileInfo],
) -> (Option<String>, Vec<String>) {
    let manifest_file = channel.manifest_filename();
    let mut resolved = Vec::new();

    // 1) An extension set for development comes before everything else.
    let configured = installer::configured_extension_id();
    if configured != installer::PUBLISHED_EXTENSION_ID {
        push_unique_id(&mut resolved, configured.clone());
    }

    // 2) Origins from manifests owned by THIS host's wrapper (and Windows sidecar) only.
    for target in env.browser_targets(channel) {
        let manifest_path = target.manifest_dir.join(&manifest_file);
        if let Some(manifest) = parse_manifest_at(&manifest_path)
            && installer::manifest_owned_by_env(env, &manifest.path)
        {
            for id in extract_valid_extension_ids(&manifest.allowed_origins) {
                push_unique_id(&mut resolved, id);
            }
        }
    }

    // 3) Validated extension IDs from live connected profiles (enables repair if manifests were deleted).
    for profile in profiles {
        push_unique_id(&mut resolved, profile.extension_id.trim().to_owned());
    }

    // 4) The store's extension, so that nobody has to know an ID.
    push_unique_id(&mut resolved, configured);

    let default_id = resolved.first().cloned();
    (default_id, resolved)
}

fn build_status_payload(
    env: &InstallEnv,
    broker_state: String,
    profiles: Vec<ConnectedProfileInfo>,
) -> ChromeBridgeStatusPayload {
    let channel = BridgeChannel::for_data_dir(&env.data_dir);
    let report = installer::doctor(env, channel);
    let wrapper_path = env.wrapper_path();
    let wrapper_str = wrapper_path.to_string_lossy().into_owned();
    let wrapper_exists = wrapper_path.exists();
    let manifest_file = channel.manifest_filename();

    let (default_extension_id, allowed_extension_ids) =
        collect_owned_and_default_extension_ids(env, channel, &profiles);

    let mut browsers = Vec::new();
    for target in env.browser_targets(channel) {
        let manifest_path = target.manifest_dir.join(&manifest_file);
        let parsed = parse_manifest_at(&manifest_path);
        let (installed, wrapper_matches, owned_by_other_install, needs_repair, extension_ids) =
            match parsed {
                Some(manifest) => {
                    let owned = installer::manifest_owned_by_env(env, &manifest.path);
                    let matches_live = owned && wrapper_exists;
                    let other_install = !owned;
                    let repair = owned && !wrapper_exists;
                    let ids = if owned {
                        extract_valid_extension_ids(&manifest.allowed_origins)
                    } else {
                        Vec::new()
                    };
                    (true, matches_live, other_install, repair, ids)
                }
                None => (false, false, false, false, Vec::new()),
            };
        browsers.push(ChromeBridgeBrowserItem {
            browser_id: target.id.to_owned(),
            display_name: target.display_name.to_owned(),
            detected: target.detect_dir.exists(),
            installed,
            wrapper_matches,
            owned_by_other_install,
            needs_repair,
            manifest_path: redact_home_path(&manifest_path.display().to_string(), &env.home_dir),
            extension_ids,
        });
    }

    let connected_profiles = profiles
        .into_iter()
        .map(|p| ChromeBridgeProfileItem {
            profile_key: p.profile_key,
            profile_label: p.profile_label,
            browser_family: p.browser_family,
            chrome_version: p.chrome_version,
            extension_id: p.extension_id,
            extension_version: p.extension_version,
            attached_tab_count: p.attached_tabs.len(),
            file_scheme_access: p.file_scheme_access,
        })
        .collect();

    let doctor_checks = report
        .diagnostics
        .into_iter()
        .map(|d| ChromeBridgeDoctorCheckItem {
            id: d.name,
            status: d.status,
        })
        .collect();

    let channel_str = match channel {
        BridgeChannel::Stable => "stable",
        BridgeChannel::Dev => "dev",
    };
    let os_str = match env.os {
        installer::TargetOs::MacOs => "macos",
        installer::TargetOs::Linux => "linux",
        installer::TargetOs::Windows => "windows",
    };

    ChromeBridgeStatusPayload {
        channel: channel_str.to_owned(),
        host_name: channel.host_name().to_owned(),
        os: os_str.to_owned(),
        broker_state,
        wrapper_exists,
        wrapper_path: redact_home_path(&wrapper_str, &env.home_dir),
        default_extension_id,
        chrome_web_store_url: installer::store_url_for(&installer::configured_extension_id())
            .map(str::to_owned),
        allowed_extension_ids,
        connected_profiles,
        browsers,
        doctor_checks,
    }
}

async fn get_status(
    State(state): State<ChromeBridgeHttpState>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> HttpAnswer {
    check_bearer_auth(&state, &headers)?;
    let remote = resolve_remote_machine(&state, &headers, query.as_deref())?;
    if let Some(machine_id) = remote {
        let route = ("GET", "/api/browser/chrome-bridge/status");
        let outdated = "Update GOAT 2 on that machine to inspect Chrome Extension Bridge remotely.";
        return Ok(relay(&state, &headers, &machine_id, route, None, outdated).await);
    }

    let (broker_state, profiles) = broker_state_and_profiles(&*state.host);
    let data_dir = state.data_dir.clone();
    let factory = state.env_factory.clone();
    let answer = match tokio::task::spawn_blocking(move || {
        let env = factory(&data_dir)?;
        Ok::<_, String>(build_status_payload(&env, broker_state, profiles))
    })
    .await
    {
        Ok(Ok(payload)) => ok_json(&state, &headers, payload),
        Ok(Err(msg)) => error_json(
            &state,
            &headers,
            StatusCode::INTERNAL_SERVER_ERROR,
            "chrome_bridge_error",
            &msg,
        ),
        Err(_) => error_json(
            &state,
            &headers,
            StatusCode::INTERNAL_SERVER_ERROR,
            "chrome_bridge_error",
            "Chrome bridge status task aborted.",
        ),
    };
    Ok(answer)
}

async fn post_install(
    State(state): State<ChromeBridgeHttpState>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Body,
) -> HttpAnswer {
    check_bearer_auth(&state, &headers)?;
    let remote = resolve_remote_machine(&state, &headers, query.as_deref())?;
    let bytes = match read_bounded_body(&headers, body, MAX_BODY_BYTES).await {
        Ok(b) => b,
        Err(_) => {
            return Ok(error_json(
                &state,
                &headers,
                StatusCode::PAYLOAD_TOO_LARGE,
                "payload_too_large",
                "Request body exceeds 16 KiB limit.",
            ));
        }
    };
    let req: InstallRequestBody = if bytes.is_empty() {
        InstallRequestBody::default()
    } else {
        match serde_json::from_slice(&bytes) {
            Ok(parsed) => parsed,
            Err(_) => {
                return Ok(error_json(
                    &state,
                    &headers,
                    StatusCode::BAD_REQUEST,
                    "invalid_request",
                    "Invalid JSON body.",
                ));
            }
        }
    };

    // Fail-closed validation before proxying or taking the mutation lock.
    let explicit_ext_id = match req.extension_id.as_deref().map(str::trim) {
        Some("") | None => None,
        Some(raw) => {
            if !validate_extension_id(raw) {
                return Ok(error_json(
                    &state,
                    &headers,
                    StatusCode::BAD_REQUEST,
                    "invalid_extension_id",
                    "Chrome extension ID must be 32 lowercase characters (a-p).",
                ));
            }
            Some(raw.to_owned())
        }
    };
    if req.browsers.len() > MAX_BROWSERS_LIST {
        return Ok(error_json(
            &state,
            &headers,
            StatusCode::BAD_REQUEST,
            "invalid_browser",
            "Too many browser IDs requested.",
        ));
    }

    if let Some(machine_id) = remote {
        let route = ("POST", "/api/browser/chrome-bridge/install");
        let outdated = "Update GOAT 2 on that machine to install Chrome Extension Bridge remotely.";
        return Ok(relay(&state, &headers, &machine_id, route, Some(&bytes), outdated).await);
    }

    let _guard = GLOBAL_INSTALL_LOCK.lock().await;
    let (broker_state, profiles) = broker_state_and_profiles(&*state.host);
    let data_dir = state.data_dir.clone();
    let factory = state.env_factory.clone();

    enum InstallOutcome {
        Ok(Box<ChromeBridgeStatusPayload>),
        BadRequest(&'static str, String),
        Conflict(Vec<String>),
        Internal(String),
    }

    let outcome = tokio::task::spawn_blocking(move || {
        let env = match factory(&data_dir) {
            Ok(e) => e,
            Err(msg) => return InstallOutcome::Internal(msg),
        };
        let channel = BridgeChannel::for_data_dir(&env.data_dir);
        let targets = env.browser_targets(channel);

        // Validate explicit browser IDs strictly.
        if !req.browsers.is_empty() {
            for browser_id in &req.browsers {
                if !targets.iter().any(|t| t.id == browser_id) {
                    return InstallOutcome::BadRequest(
                        "invalid_browser",
                        format!("Unknown Chromium browser ID '{browser_id}'."),
                    );
                }
            }
        }

        // Check ownership of target manifests (including Windows data-dir sidecar) before overwriting.
        let manifest_file = channel.manifest_filename();
        let mut conflicting_browsers = Vec::new();
        for target in &targets {
            let selected = if !req.browsers.is_empty() {
                req.browsers.iter().any(|b| b == target.id)
            } else {
                req.all_browsers
                    || target.detect_dir.exists()
                    || env.os == installer::TargetOs::Windows
            };
            if !selected {
                continue;
            }
            let manifest_path = target.manifest_dir.join(&manifest_file);
            if let Some(existing) = parse_manifest_at(&manifest_path)
                && !installer::manifest_owned_by_env(&env, &existing.path)
            {
                conflicting_browsers.push(target.display_name.to_owned());
            }
        }
        if !conflicting_browsers.is_empty() && !req.take_over {
            return InstallOutcome::Conflict(conflicting_browsers);
        }

        // Resolve extension IDs: merge explicit ID with already-owned IDs so existing allowed
        // origins on this host are not silently dropped.
        let (_default_id, mut extension_ids) =
            collect_owned_and_default_extension_ids(&env, channel, &profiles);
        if let Some(id) = explicit_ext_id
            && !extension_ids.iter().any(|existing| existing == &id)
        {
            extension_ids.insert(0, id);
        }

        let opts = InstallOptions {
            channel,
            extension_ids,
            all_browsers: req.all_browsers,
            browsers: req.browsers,
        };
        if let Err(msg) = installer::install(&env, &opts) {
            return InstallOutcome::Internal(redact_home_in_text(&msg, &env.home_dir));
        }
        InstallOutcome::Ok(Box::new(build_status_payload(&env, broker_state, profiles)))
    })
    .await;

    Ok(match outcome {
        Ok(InstallOutcome::Ok(payload)) => ok_json(&state, &headers, *payload),
        Ok(InstallOutcome::BadRequest(code, msg)) => {
            error_json(&state, &headers, StatusCode::BAD_REQUEST, code, &msg)
        }
        Ok(InstallOutcome::Conflict(browsers)) => finish_no_store(
            &state,
            &headers,
            json_response(
                StatusCode::CONFLICT,
                json!({
                    "error": {
                        "code": "owned_by_other_install",
                        "message": "Another GOAT installation currently owns one or more browser registrations.",
                        "browsers": browsers
                    }
                }),
            ),
        ),
        Ok(InstallOutcome::Internal(msg)) => error_json(
            &state,
            &headers,
            StatusCode::INTERNAL_SERVER_ERROR,
            "chrome_bridge_error",
            &msg,
        ),
        Err(_) => error_json(
            &state,
            &headers,
            StatusCode::INTERNAL_SERVER_ERROR,
            "chrome_bridge_error",
            "Chrome bridge install task aborted.",
        ),
    })
}

async fn post_uninstall(
    State(state): State<ChromeBridgeHttpState>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Body,
) -> HttpAnswer {
    check_bearer_auth(&state, &headers)?;
    let remote = resolve_remote_machine(&state, &headers, query.as_deref())?;
    if read_bounded_body(&headers, body, MAX_BODY_BYTES)
        .await
        .is_err()
    {
        return Ok(error_json(
            &state,
            &headers,
            StatusCode::PAYLOAD_TOO_LARGE,
            "payload_too_large",
            "Request body exceeds 16 KiB limit.",
        ));
    }

    if let Some(machine_id) = remote {
        let route = ("POST", "/api/browser/chrome-bridge/uninstall");
        let outdated =
            "Update GOAT 2 on that machine to uninstall Chrome Extension Bridge remotely.";
        return Ok(relay(&state, &headers, &machine_id, route, Some(b"{}"), outdated).await);
    }

    let _guard = GLOBAL_INSTALL_LOCK.lock().await;
    let (broker_state, profiles) = broker_state_and_profiles(&*state.host);
    let data_dir = state.data_dir.clone();
    let factory = state.env_factory.clone();

    let answer = match tokio::task::spawn_blocking(move || {
        let env = factory(&data_dir)?;
        let channel = BridgeChannel::for_data_dir(&env.data_dir);
        installer::uninstall_owned(&env, channel)
            .map_err(|msg| redact_home_in_text(&msg, &env.home_dir))?;
        Ok::<_, String>(build_status_payload(&env, broker_state, profiles))
    })
    .await
    {
        Ok(Ok(payload)) => ok_json(&state, &headers, payload),
        Ok(Err(msg)) => error_json(
            &state,
            &headers,
            StatusCode::INTERNAL_SERVER_ERROR,
            "chrome_bridge_error",
            &msg,
        ),
        Err(_) => error_json(
            &state,
            &headers,
            StatusCode::INTERNAL_SERVER_ERROR,
            "chrome_bridge_error",
            "Chrome bridge uninstall task aborted.",
        ),
    };
    Ok(answer)
}

#[cfg(test)]
#[path = "chrome_bridge_http_tests.rs"]
mod tests;
