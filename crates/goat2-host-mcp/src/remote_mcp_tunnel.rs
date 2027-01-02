//! Opt-in Remote MCP Connect (`mcp.trygoat.ai`) host runtime (`#363` / Lane M5-B).
//!
//! Responsibilities:
//! 1. Persist `<data_dir>/remote_mcp.json` atomically with `0o600` permissions (`enabled: false`
//!    default, `defaultScope: "mcp:read"`, `gatewayUrl: "https://mcp.trygoat.ai"`). Never stores
//!    plaintext `g2mcp_` tokens or raw JWTs.
//! 2. Manage the opt-in outbound WebSocket bridge to `wss://<gateway_host>/host/connect` (or
//!    loopback `ws://` for local tests), authenticated with the host's Ed25519 Pen entitlement JWT.
//! 3. Dispatch incoming `{ requestId, grantId, scope, body }` JSON-RPC 2.0 envelopes into the local
//!    `crate::RemoteMcpDispatcher` under `RemoteExternalMcp`, enforcing `<= 256 KiB`
//!    request cap, `<= 8 MiB` response cap, `<= 4` concurrent in-flight semaphore, 30s timeout, and
//!    strict method allowlist (`initialize | notifications/initialized | ping | tools/list | tools/call`).
//! 4. Immediately tear down any active tunnel when `enabled` flips `false`, `revoke-all` is called,
//!    or the host shuts down.
//! 5. Proxy grant list / mint / revoke / revoke-all requests to `auth.trygoat.ai/v1/mcp/grants*`
//!    using `reqwest` with `redirect::Policy::none()` and a 15s timeout, enforcing
//!    `confirmAutonomous == true` before minting `mcp:full` grants.

use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::RemoteMcpDispatcher;
use base64::Engine as _;
use goat2_host_kit::auth::remote_mcp::{
    REMOTE_MCP_GATEWAY_URL_ENV, validate_trusted_remote_mcp_gateway_url,
};
use goat2_host_kit::auth::{
    DEFAULT_REMOTE_MCP_AUTH_URL, DEFAULT_REMOTE_MCP_GATEWAY_URL, REMOTE_MCP_CONFIG_FILE,
    REMOTE_MCP_ENCRYPTION_NOTICE, RemoteMcpScope, redact_remote_mcp_tokens,
    validate_remote_mcp_base_url,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::sync::watch;
use url::Url;

use crate::api::{McpHost, RemoteMcpHttpError};

pub mod ws_loop;

/// Maximum concurrent in-flight Remote MCP requests per host (`#363`).
pub const REMOTE_MCP_MAX_IN_FLIGHT: usize = 4;
pub(super) const REMOTE_MCP_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const AUTH_PROXY_TIMEOUT: Duration = Duration::from_secs(15);
const PEN_STATUS_TIMEOUT: Duration = Duration::from_secs(2);
const PEN_ANSWER_CAP: u64 = 64 * 1024;
const MAX_CONFIG_FILE_BYTES: usize = 16 * 1024;
const MAX_ENTITLEMENT_TOKEN_BYTES: usize = 16 * 1024;
const MAX_AUTH_RESPONSE_BYTES: usize = 1024 * 1024;
const MAX_LABEL_CHARS: usize = 64;
const ALLOWED_TTL_DAYS: &[u64] = &[7, 30, 90];

fn default_gateway_url() -> String {
    DEFAULT_REMOTE_MCP_GATEWAY_URL.to_owned()
}

/// Persisted opt-in Remote MCP configuration stored in `<data_dir>/remote_mcp.json` (`0o600`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteMcpConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub default_scope: RemoteMcpScope,
    #[serde(default = "default_gateway_url")]
    pub gateway_url: String,
}

impl Default for RemoteMcpConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            default_scope: RemoteMcpScope::Read,
            gateway_url: default_gateway_url(),
        }
    }
}

/// Runtime connection state of the outbound Remote MCP WebSocket tunnel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteMcpTunnelState {
    Off,
    Connecting,
    Connected,
    Error,
}

impl RemoteMcpTunnelState {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Connecting => "connecting",
            Self::Connected => "connected",
            Self::Error => "error",
        }
    }
}

/// Optional test overrides avoiding process-wide environment variable races.
#[derive(Clone, Default)]
pub struct RemoteMcpTestOverrides {
    pub auth_url: Option<String>,
    pub node_id: Option<String>,
    pub entitlement_token: Option<String>,
    pub configured_gateway_url: Option<String>,
    pub connect_timeout: Option<Duration>,
    pub ping_interval: Option<Duration>,
    pub pong_timeout: Option<Duration>,
    #[cfg(any(test, feature = "test-support"))]
    pub in_flight_hook: Option<Arc<ws_loop::TestInFlightHook>>,
}

pub(super) struct RuntimeSlot {
    pub(super) config: RemoteMcpConfig,
    pub(super) state: RemoteMcpTunnelState,
    pub(super) last_error: Option<String>,
    pub(super) shutdown_tx: Option<watch::Sender<bool>>,
    pub(super) task: Option<tokio::task::JoinHandle<()>>,
    pub(super) generation: u64,
}

/// Host-owned coordinator for opt-in Remote MCP Connect (`mcp.trygoat.ai`).
pub struct RemoteMcpController {
    data_dir: PathBuf,
    http: Result<reqwest::Client, String>,
    http_h1: Result<reqwest::Client, String>,
    h2_fallback: goat2_host_kit::outbound::H2FallbackStore,
    runtime: Arc<Mutex<RuntimeSlot>>,
    overrides: Arc<Mutex<RemoteMcpTestOverrides>>,
    config_op_mu: tokio::sync::Mutex<()>,
}

impl RemoteMcpController {
    pub fn new(data_dir: PathBuf) -> Self {
        let config = load_config_from_disk(&data_dir).unwrap_or_default();
        let h2_fallback =
            goat2_host_kit::outbound::H2FallbackStore::new(Some(data_dir.join("h2_fallback.json")));
        let http = goat2_host_kit::outbound::hardened_client_builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(AUTH_PROXY_TIMEOUT)
            .build()
            .map_err(|error| error.to_string());
        let http_h1 = goat2_host_kit::outbound::hardened_client_builder()
            .http1_only()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(AUTH_PROXY_TIMEOUT)
            .build()
            .map_err(|error| error.to_string());
        Self {
            data_dir,
            http,
            http_h1,
            h2_fallback,
            runtime: Arc::new(Mutex::new(RuntimeSlot {
                config,
                state: RemoteMcpTunnelState::Off,
                last_error: None,
                shutdown_tx: None,
                task: None,
                generation: 0,
            })),
            overrides: Arc::new(Mutex::new(RemoteMcpTestOverrides::default())),
            config_op_mu: tokio::sync::Mutex::new(()),
        }
    }

    /// Install test overrides for auth URL, node ID, and host entitlement JWT.
    pub fn set_test_overrides(&self, overrides: RemoteMcpTestOverrides) {
        *self.overrides.lock().unwrap_or_else(|p| p.into_inner()) = overrides;
    }

    pub fn config_path(&self) -> PathBuf {
        self.data_dir.join(REMOTE_MCP_CONFIG_FILE)
    }

    pub fn config(&self) -> RemoteMcpConfig {
        self.runtime
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .config
            .clone()
    }

    pub fn tunnel_state(&self) -> RemoteMcpTunnelState {
        self.runtime.lock().unwrap_or_else(|p| p.into_inner()).state
    }

    /// Start the outbound WS bridge on host boot ONLY when `remote_mcp.json` explicitly opted in.
    pub fn start_if_enabled(&self, host: Arc<dyn McpHost>) {
        let enabled = self.config().enabled;
        if enabled {
            self.reconcile_tunnel(host);
        }
    }

    fn take_tunnel_handles(
        &self,
    ) -> (
        Option<watch::Sender<bool>>,
        Option<tokio::task::JoinHandle<()>>,
    ) {
        let mut slot = self.runtime.lock().unwrap_or_else(|p| p.into_inner());
        slot.generation = slot.generation.wrapping_add(1);
        slot.state = RemoteMcpTunnelState::Off;
        slot.last_error = None;
        (slot.shutdown_tx.take(), slot.task.take())
    }

    /// Immediately tear down any active outbound WS tunnel (used on `enabled: false`, `revoke-all`,
    /// and `Host::shutdown`), giving the session a brief grace window to flush `Message::Close`
    /// and abort in-flight tasks before hard-aborting.
    pub fn stop_tunnel(&self) {
        let (tx, task) = self.take_tunnel_handles();
        if let Some(tx) = tx {
            let _ = tx.send(true);
        }
        if let Some(task) = task {
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn(ws_loop::await_or_abort_tunnel(task));
            } else {
                task.abort();
            }
        }
    }

    async fn stop_tunnel_graceful(&self) {
        let (tx, task) = self.take_tunnel_handles();
        if let Some(tx) = tx {
            let _ = tx.send(true);
        }
        if let Some(task) = task {
            ws_loop::await_or_abort_tunnel(task).await;
        }
    }

    /// Reconcile the live outbound WS tunnel against the persisted configuration.
    pub fn reconcile_tunnel(&self, host: Arc<dyn McpHost>) {
        self.stop_tunnel();
        let cfg = self.config();
        if !cfg.enabled {
            return;
        }

        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let generation = {
            let mut slot = self.runtime.lock().unwrap_or_else(|p| p.into_inner());
            slot.generation = slot.generation.wrapping_add(1);
            slot.state = RemoteMcpTunnelState::Connecting;
            slot.last_error = None;
            slot.shutdown_tx = Some(shutdown_tx);
            slot.generation
        };

        let runtime = self.runtime.clone();
        let overrides = self.overrides.clone();
        let data_dir = self.data_dir.clone();
        let gateway_url = cfg.gateway_url;
        let dispatcher = RemoteMcpDispatcher::new(host);

        let task = tokio::spawn(async move {
            ws_loop::run_tunnel_loop(
                runtime,
                overrides,
                data_dir,
                gateway_url,
                dispatcher,
                generation,
                shutdown_rx,
            )
            .await;
        });

        let mut slot = self.runtime.lock().unwrap_or_else(|p| p.into_inner());
        if slot.generation == generation {
            slot.task = Some(task);
        } else {
            task.abort();
        }
    }

    /// `GET /api/fleet/remote-mcp/status`
    pub async fn status(&self) -> Result<Value, RemoteMcpHttpError> {
        let (cfg, state, last_error) = {
            let slot = self.runtime.lock().unwrap_or_else(|p| p.into_inner());
            (slot.config.clone(), slot.state, slot.last_error.clone())
        };
        let node_id = self.resolve_node_id().await;
        let mcp_endpoint = node_id
            .as_deref()
            .map(|nid| format!("{}/m/{nid}/mcp", cfg.gateway_url.trim_end_matches('/')));

        let grants = match (node_id.as_deref(), self.read_entitlement_token()) {
            (Some(nid), Some(token)) => self.fetch_grants_best_effort(nid, &token).await,
            _ => Vec::new(),
        };

        let mut body = json!({
            "enabled": cfg.enabled,
            "state": state.as_str(),
            "gatewayUrl": cfg.gateway_url,
            "mcpEndpoint": mcp_endpoint,
            "defaultScope": cfg.default_scope.as_str(),
            "encryptionNotice": REMOTE_MCP_ENCRYPTION_NOTICE,
            "grants": grants,
        });
        if let Some(err) = last_error {
            body["lastError"] = json!(err);
        }
        Ok(body)
    }

    async fn persist_config_async(
        &self,
        next: &RemoteMcpConfig,
        context: &str,
    ) -> Result<(), RemoteMcpHttpError> {
        let (data_dir, to_write) = (self.data_dir.clone(), next.clone());
        let mk_err = |msg: String| RemoteMcpHttpError::new(500, "config_persist_failed", msg);
        tokio::task::spawn_blocking(move || write_config_atomic_0600(&data_dir, &to_write))
            .await
            .map_err(|err| mk_err(format!("{context}: {err}")))?
            .map_err(|err| mk_err(format!("{context}: {err}")))
    }

    /// `POST /api/fleet/remote-mcp/settings`
    pub async fn update_settings(
        &self,
        host: Arc<dyn McpHost>,
        body: Value,
    ) -> Result<Value, RemoteMcpHttpError> {
        let obj = body.as_object().ok_or_else(|| {
            RemoteMcpHttpError::bad_request(
                "invalid_request",
                "Settings payload must be a JSON object.",
            )
        })?;
        let enabled_update = obj
            .get("enabled")
            .map(|v| {
                v.as_bool().ok_or_else(|| {
                    RemoteMcpHttpError::bad_request(
                        "invalid_enabled",
                        "'enabled' must be a boolean.",
                    )
                })
            })
            .transpose()?;
        let scope_update = obj
            .get("defaultScope")
            .map(|v| {
                let s = v.as_str().ok_or_else(|| {
                    RemoteMcpHttpError::bad_request(
                        "invalid_scope",
                        "'defaultScope' must be a valid Remote MCP scope string.",
                    )
                })?;
                RemoteMcpScope::parse(s).ok_or_else(|| {
                    RemoteMcpHttpError::bad_request(
                        "invalid_scope",
                        "defaultScope must be 'mcp:read', 'mcp:read mcp:act', or 'mcp:full'.",
                    )
                })
            })
            .transpose()?;
        let gw_update = obj
            .get("gatewayUrl")
            .map(|v| {
                let gw_str = v.as_str().ok_or_else(|| {
                    RemoteMcpHttpError::bad_request(
                        "invalid_gateway_url",
                        "'gatewayUrl' must be a string.",
                    )
                })?;
                let configured = ws_loop::configured_gateway_url_from(&self.overrides);
                validate_trusted_remote_mcp_gateway_url(gw_str, configured.as_deref())
                    .map_err(|msg| RemoteMcpHttpError::bad_request("invalid_gateway_url", msg))
            })
            .transpose()?;

        {
            let _op_guard = self.config_op_mu.lock().await;
            let mut next = self.config();
            if let Some(enabled) = enabled_update {
                next.enabled = enabled;
            }
            if let Some(scope) = scope_update {
                next.default_scope = scope;
            }
            if let Some(gw) = gw_update {
                next.gateway_url = gw;
            }
            self.persist_config_async(&next, "Failed to persist Remote MCP configuration")
                .await?;
            self.runtime
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .config = next;
            self.stop_tunnel_graceful().await;
            self.reconcile_tunnel(host);
        }

        self.status().await
    }

    /// `POST /api/fleet/remote-mcp/grants`
    pub async fn create_grant(&self, body: Value) -> Result<Value, RemoteMcpHttpError> {
        let obj = body.as_object().ok_or_else(|| {
            RemoteMcpHttpError::bad_request(
                "invalid_request",
                "Grant payload must be a JSON object.",
            )
        })?;

        let label = obj
            .get("label")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.chars().count() <= MAX_LABEL_CHARS)
            .ok_or_else(|| {
                RemoteMcpHttpError::bad_request(
                    "invalid_label",
                    "Grant label must be 1 to 64 characters.",
                )
            })?
            .to_owned();

        let scope_str = obj.get("scope").and_then(Value::as_str).ok_or_else(|| {
            RemoteMcpHttpError::bad_request("invalid_scope", "Grant scope is required.")
        })?;
        let scope = RemoteMcpScope::parse(scope_str).ok_or_else(|| {
            RemoteMcpHttpError::bad_request(
                "invalid_scope",
                "Grant scope must be 'mcp:read', 'mcp:read mcp:act', or 'mcp:full'.",
            )
        })?;

        let ttl_days = obj
            .get("ttlDays")
            .and_then(Value::as_u64)
            .filter(|d| ALLOWED_TTL_DAYS.contains(d))
            .ok_or_else(|| {
                RemoteMcpHttpError::bad_request("invalid_ttl_days", "ttlDays must be 7, 30, or 90.")
            })?;

        let confirm_autonomous = obj
            .get("confirmAutonomous")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        if scope == RemoteMcpScope::Full && !confirm_autonomous {
            return Err(RemoteMcpHttpError::bad_request(
                "autonomous_confirmation_required",
                "Creating an mcp:full grant requires confirmAutonomous: true.",
            ));
        }

        let (node_id, token) = self.require_signed_in_credentials().await?;
        let auth_url = self.resolve_auth_url();
        let endpoint = format!("{auth_url}/v1/mcp/grants");

        let mut req_payload = json!({
            "nodeId": node_id,
            "label": label,
            "scope": scope.as_str(),
            "ttlDays": ttl_days,
        });
        if scope == RemoteMcpScope::Full {
            req_payload["confirmAutonomous"] = json!(true);
        }

        let endpoint_url = Url::parse(&endpoint).ok();
        let resp = self
            .http_client_for(endpoint_url.as_ref())?
            .post(&endpoint)
            .bearer_auth(&token)
            .json(&req_payload)
            .send()
            .await
            .map_err(|err| {
                if let Some(u) = &endpoint_url {
                    let _ = goat2_host_kit::outbound::observe_reqwest_error(
                        u,
                        &err,
                        Some(&self.h2_fallback),
                    );
                }
                RemoteMcpHttpError::unavailable(
                    "auth_service_unreachable",
                    sanitize_upstream_message(
                        &format!("Failed to reach auth service: {err}"),
                        &token,
                    ),
                )
            })?;

        let status = resp.status().as_u16();
        let parsed = read_json_bounded(resp).await;
        if !(200..300).contains(&status) {
            return Err(map_upstream_error(status, parsed.as_ref(), &token));
        }

        let val = parsed.ok_or_else(|| {
            RemoteMcpHttpError::upstream(
                502,
                "invalid_upstream_response",
                "Invalid JSON from auth service.",
            )
        })?;
        let grant = val.get("grant").cloned().ok_or_else(|| {
            RemoteMcpHttpError::upstream(
                502,
                "invalid_upstream_response",
                "Auth service omitted grant metadata.",
            )
        })?;
        let issued_token = val
            .get("token")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                RemoteMcpHttpError::upstream(
                    502,
                    "invalid_upstream_response",
                    "Auth service omitted one-time grant token.",
                )
            })?;

        // Return one-time token strictly in-memory for this HTTP response; NEVER persist on disk.
        Ok(json!({
            "grant": grant,
            "token": issued_token,
        }))
    }

    /// `POST /api/fleet/remote-mcp/revoke`
    pub async fn revoke_grant(&self, grant_id: &str) -> Result<Value, RemoteMcpHttpError> {
        let grant_id = grant_id.trim();
        if !is_valid_grant_id(grant_id) {
            return Err(RemoteMcpHttpError::bad_request(
                "invalid_grant_id",
                "grantId must be 1 to 128 safe identifier characters.",
            ));
        }

        let (_node_id, token) = self.require_signed_in_credentials().await?;
        let auth_url = self.resolve_auth_url();
        let endpoint = format!("{auth_url}/v1/mcp/grants/{grant_id}/revoke");

        let endpoint_url = Url::parse(&endpoint).ok();
        let resp = self
            .http_client_for(endpoint_url.as_ref())?
            .post(&endpoint)
            .bearer_auth(&token)
            .json(&json!({}))
            .send()
            .await
            .map_err(|err| {
                if let Some(u) = &endpoint_url {
                    let _ = goat2_host_kit::outbound::observe_reqwest_error(
                        u,
                        &err,
                        Some(&self.h2_fallback),
                    );
                }
                RemoteMcpHttpError::unavailable(
                    "auth_service_unreachable",
                    sanitize_upstream_message(
                        &format!("Failed to reach auth service: {err}"),
                        &token,
                    ),
                )
            })?;

        let status = resp.status().as_u16();
        let parsed = read_json_bounded(resp).await;
        if !(200..300).contains(&status) {
            return Err(map_upstream_error(status, parsed.as_ref(), &token));
        }
        let revoked = parsed
            .as_ref()
            .and_then(|v| v.get("revoked"))
            .cloned()
            .unwrap_or_else(|| json!(1));
        Ok(json!({ "revoked": revoked }))
    }

    /// `POST /api/fleet/remote-mcp/revoke-all`
    ///
    /// Immediately tears down any active outbound WS tunnel AND persists `enabled: false` before
    /// revoking all grants for this node at `auth.trygoat.ai`.
    pub async fn revoke_all(&self) -> Result<Value, RemoteMcpHttpError> {
        // 1. Serialize kill-switch state transition with `update_settings` so concurrent settings
        //    writes cannot resurrect the tunnel after `revoke_all()`.
        {
            let _op_guard = self.config_op_mu.lock().await;
            self.stop_tunnel_graceful().await;
            let mut next = self.config();
            next.enabled = false;
            self.persist_config_async(&next, "Failed to persist disabled Remote MCP state")
                .await?;
            let mut slot = self.runtime.lock().unwrap_or_else(|p| p.into_inner());
            slot.config = next;
            slot.state = RemoteMcpTunnelState::Off;
            slot.last_error = None;
        }

        // 2. Revoke all grants for this host at auth.trygoat.ai if signed in.
        let Some(node_id) = self.resolve_node_id().await else {
            return Ok(json!({ "revoked": 0, "enabled": false, "state": "off" }));
        };
        let Some(token) = self.read_entitlement_token() else {
            return Ok(json!({ "revoked": 0, "enabled": false, "state": "off" }));
        };

        let auth_url = self.resolve_auth_url();
        let endpoint = format!("{auth_url}/v1/mcp/grants/revoke-all");
        let endpoint_url = Url::parse(&endpoint).ok();
        let resp = self
            .http_client_for(endpoint_url.as_ref())?
            .post(&endpoint)
            .bearer_auth(&token)
            .json(&json!({ "nodeId": node_id }))
            .send()
            .await
            .map_err(|err| {
                if let Some(u) = &endpoint_url {
                    let _ = goat2_host_kit::outbound::observe_reqwest_error(
                        u,
                        &err,
                        Some(&self.h2_fallback),
                    );
                }
                RemoteMcpHttpError::unavailable(
                    "auth_service_unreachable",
                    sanitize_upstream_message(
                        &format!("Failed to reach auth service: {err}"),
                        &token,
                    ),
                )
            })?;

        let status = resp.status().as_u16();
        let parsed = read_json_bounded(resp).await;
        if !(200..300).contains(&status) {
            return Err(map_upstream_error(status, parsed.as_ref(), &token));
        }

        let revoked = parsed
            .as_ref()
            .and_then(|v| v.get("revoked"))
            .cloned()
            .unwrap_or_else(|| json!(0));
        Ok(json!({
            "revoked": revoked,
            "enabled": false,
            "state": "off",
        }))
    }

    fn http_client_for(&self, url: Option<&Url>) -> Result<&reqwest::Client, RemoteMcpHttpError> {
        let slot = if url.is_some_and(|u| self.h2_fallback.prefers_http1(u)) {
            &self.http_h1
        } else {
            &self.http
        };
        slot.as_ref().map_err(|error| {
            RemoteMcpHttpError::unavailable(
                "auth_service_unreachable",
                format!("Failed to initialize auth service client: {error}"),
            )
        })
    }

    async fn fetch_grants_best_effort(&self, node_id: &str, token: &str) -> Vec<Value> {
        let auth_url = self.resolve_auth_url();
        let Ok(mut url) = Url::parse(&format!("{auth_url}/v1/mcp/grants")) else {
            return Vec::new();
        };
        url.query_pairs_mut().append_pair("nodeId", node_id);
        let was_h1 = self.h2_fallback.prefers_http1(&url);
        let Ok(http) = self.http_client_for(Some(&url)) else {
            return Vec::new();
        };
        let resp = match http.get(url.clone()).bearer_auth(token).send().await {
            Ok(resp) => resp,
            Err(err) => {
                let latched = self.h2_fallback.record_if_h2_error(&url, &err);
                let _ = goat2_host_kit::outbound::shared_tls_log_limiter()
                    .log_reqwest_error(&url, &err);
                if !was_h1
                    && latched
                    && let Ok(h1) = self.http_h1.as_ref()
                    && let Ok(retry_resp) = h1.get(url.clone()).bearer_auth(token).send().await
                {
                    retry_resp
                } else {
                    return Vec::new();
                }
            }
        };
        if !resp.status().is_success() {
            return Vec::new();
        }
        let Some(val) = read_json_bounded(resp).await else {
            return Vec::new();
        };
        val.get("grants")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .map(strip_sensitive_grant_fields)
            .collect()
    }

    async fn require_signed_in_credentials(&self) -> Result<(String, String), RemoteMcpHttpError> {
        let Some(token) = self.read_entitlement_token() else {
            return Err(RemoteMcpHttpError::unauthorized(
                "not_signed_in",
                "Sign in to your GOAT cloud account before managing Remote MCP grants.",
            ));
        };
        let Some(node_id) = self.resolve_node_id().await else {
            return Err(RemoteMcpHttpError::unavailable(
                "pen_node_unavailable",
                "Local Pen node identity is not ready yet.",
            ));
        };
        Ok((node_id, token))
    }

    fn resolve_auth_url(&self) -> String {
        if let Some(url) = self
            .overrides
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .auth_url
            .clone()
        {
            return url.trim_end_matches('/').to_owned();
        }
        for key in ["GOAT2_PEN_LOGIN", "GOAT2_LOGIN_URL"] {
            if let Ok(raw) = std::env::var(key)
                && let Ok(valid) = validate_remote_mcp_base_url(&raw)
            {
                return valid;
            }
        }
        DEFAULT_REMOTE_MCP_AUTH_URL.to_owned()
    }

    fn read_entitlement_token(&self) -> Option<String> {
        read_entitlement_token_from(&self.data_dir, &self.overrides)
    }

    async fn resolve_node_id(&self) -> Option<String> {
        resolve_node_id_from(&self.data_dir, &self.overrides).await
    }
}

fn read_file_bounded_no_symlink(path: &Path, max_bytes: usize) -> Option<String> {
    let sym_meta = fs::symlink_metadata(path).ok()?;
    if !sym_meta.file_type().is_file() {
        return None;
    }

    #[cfg(unix)]
    let file = {
        use std::os::unix::fs::OpenOptionsExt as _;
        fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(path)
            .ok()?
    };
    #[cfg(not(unix))]
    let file = fs::OpenOptions::new().read(true).open(path).ok()?;

    let meta = file.metadata().ok()?;
    if !meta.file_type().is_file() || meta.len() > max_bytes as u64 {
        return None;
    }
    let mut buf = Vec::with_capacity((meta.len() as usize).min(max_bytes));
    file.take((max_bytes + 1) as u64)
        .read_to_end(&mut buf)
        .ok()?;
    if buf.len() > max_bytes {
        return None;
    }
    String::from_utf8(buf).ok()
}

fn load_config_from_disk(data_dir: &Path) -> Option<RemoteMcpConfig> {
    let path = data_dir.join(REMOTE_MCP_CONFIG_FILE);
    let raw = read_file_bounded_no_symlink(&path, MAX_CONFIG_FILE_BYTES)?;
    let mut cfg: RemoteMcpConfig = serde_json::from_str(&raw).ok()?;
    let configured = std::env::var(REMOTE_MCP_GATEWAY_URL_ENV).ok();
    match validate_trusted_remote_mcp_gateway_url(&cfg.gateway_url, configured.as_deref()) {
        Ok(valid) => cfg.gateway_url = valid,
        Err(_) => cfg.gateway_url = default_gateway_url(),
    }
    Some(cfg)
}

pub fn write_config_atomic_0600(data_dir: &Path, config: &RemoteMcpConfig) -> std::io::Result<()> {
    fs::create_dir_all(data_dir)?;
    let mut encoded = serde_json::to_vec_pretty(config)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    encoded.push(b'\n');
    goat2_host_kit::durable_fs::write_file_atomic_private(
        &data_dir.join(REMOTE_MCP_CONFIG_FILE),
        &encoded,
    )
}

pub(super) fn read_entitlement_token_from(
    data_dir: &Path,
    overrides: &Arc<Mutex<RemoteMcpTestOverrides>>,
) -> Option<String> {
    if let Some(tok) = overrides
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .entitlement_token
        .clone()
    {
        let trimmed = tok.trim().to_owned();
        return (!trimmed.is_empty()).then_some(trimmed);
    }
    let pen_dir = data_dir.join("pen");
    if fs::symlink_metadata(&pen_dir).is_ok_and(|m| m.file_type().is_symlink()) {
        return None;
    }
    let path = pen_dir.join("entitlement.token");
    let raw = read_file_bounded_no_symlink(&path, MAX_ENTITLEMENT_TOKEN_BYTES)?;
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_ENTITLEMENT_TOKEN_BYTES {
        return None;
    }
    Some(trimmed.to_owned())
}

pub(super) async fn resolve_node_id_from(
    data_dir: &Path,
    overrides: &Arc<Mutex<RemoteMcpTestOverrides>>,
) -> Option<String> {
    if let Some(nid) = overrides
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .node_id
        .clone()
    {
        let trimmed = nid.trim().to_owned();
        return (!trimmed.is_empty()).then_some(trimmed);
    }

    if let Some(nid) = query_pen_node_id(data_dir).await {
        return Some(nid);
    }

    if let Some(tok) = read_entitlement_token_from(data_dir, overrides)
        && let Some(nid) = decode_jwt_node_id(&tok)
    {
        return Some(nid);
    }
    None
}

async fn query_pen_node_id(data_dir: &Path) -> Option<String> {
    let node = goat2_host_peer::pen::pen_node(data_dir);
    let fut = async move {
        let stream = goat2_mesh::pen::connect(&node).await.ok()?;
        let mut reader = BufReader::new(stream);
        reader
            .get_mut()
            .write_all(b"{\"op\":\"status\"}\n")
            .await
            .ok()?;
        let mut line = Vec::new();
        let n = reader
            .take(PEN_ANSWER_CAP + 1)
            .read_until(b'\n', &mut line)
            .await
            .ok()?;
        if n == 0 || line.len() as u64 > PEN_ANSWER_CAP {
            return None;
        }
        let val: Value = serde_json::from_slice(&line).ok()?;
        val.get("nodeId")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    tokio::time::timeout(PEN_STATUS_TIMEOUT, fut)
        .await
        .ok()
        .flatten()
}

fn decode_jwt_node_id(jwt: &str) -> Option<String> {
    let mut parts = jwt.split('.');
    let _header = parts.next()?;
    let payload_b64 = parts.next()?;
    let _sig = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    let decoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload_b64)
        .ok()?;
    let val: Value = serde_json::from_slice(&decoded).ok()?;
    for key in ["nodeId", "node_id", "nid"] {
        if let Some(s) = val.get(key).and_then(Value::as_str) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    None
}

fn is_valid_grant_id(raw: &str) -> bool {
    !raw.is_empty()
        && raw.len() <= 128
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn strip_sensitive_grant_fields(mut grant: Value) -> Value {
    if let Some(obj) = grant.as_object_mut() {
        obj.remove("token");
        obj.remove("tokenHash");
        obj.remove("secret");
        obj.remove("entitlement");
        obj.remove("jwt");
    }
    grant
}

async fn read_json_bounded(mut resp: reqwest::Response) -> Option<Value> {
    if let Some(len) = resp.content_length()
        && len > MAX_AUTH_RESPONSE_BYTES as u64
    {
        return None;
    }
    let initial_cap = resp
        .content_length()
        .and_then(|n| usize::try_from(n).ok())
        .map(|n| n.min(64 * 1024))
        .unwrap_or(0);
    let mut buf = Vec::with_capacity(initial_cap);
    while let Some(chunk) = resp.chunk().await.ok()? {
        if buf.len().saturating_add(chunk.len()) > MAX_AUTH_RESPONSE_BYTES {
            return None;
        }
        buf.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&buf).ok()
}

fn map_upstream_error(status: u16, body: Option<&Value>, raw_jwt: &str) -> RemoteMcpHttpError {
    let code = body
        .and_then(|v| {
            v.get("code")
                .or_else(|| v.get("error"))
                .and_then(Value::as_str)
        })
        .unwrap_or("upstream_error")
        .to_owned();
    let message = body
        .and_then(|v| {
            v.get("message")
                .or_else(|| v.get("error"))
                .and_then(Value::as_str)
        })
        .unwrap_or("Auth service rejected the Remote MCP request.");
    let safe_status = if (400..=599).contains(&status) {
        status
    } else {
        502
    };
    RemoteMcpHttpError::upstream(
        safe_status,
        code,
        sanitize_upstream_message(message, raw_jwt),
    )
}

pub(super) fn sanitize_upstream_message(msg: &str, raw_jwt: &str) -> String {
    let scrubbed = if !raw_jwt.is_empty() {
        msg.replace(raw_jwt, "[REDACTED_JWT]")
    } else {
        msg.to_owned()
    };
    redact_remote_mcp_tokens(&scrubbed)
}
