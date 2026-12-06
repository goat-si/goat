//! Opt-in Remote MCP Connect (`mcp.trygoat.ai`) host runtime (`#363` / Lane M5-B).
//!
//! Responsibilities:
//! 1. Persist `<data_dir>/remote_mcp.json` atomically with `0o600` permissions (`enabled: false`
//!    default, `defaultScope: "mcp:read"`, `gatewayUrl: "https://mcp.trygoat.ai"`). Never stores
//!    plaintext `g2mcp_` tokens or raw JWTs.
//! 2. Manage the opt-in outbound WebSocket bridge to `wss://<gateway_host>/host/connect` (or
//!    loopback `ws://` for local tests), authenticated with the host's Ed25519 Pen entitlement JWT.
//! 3. Dispatch incoming `{ requestId, grantId, scope, body }` JSON-RPC 2.0 envelopes into the local
//!    `goat2_host_mcp::RemoteMcpDispatcher` under `RemoteExternalMcp`, enforcing `<= 256 KiB`
//!    request cap, `<= 8 MiB` response cap, `<= 4` concurrent in-flight semaphore, 30s timeout, and
//!    strict method allowlist (`initialize | notifications/initialized | ping | tools/list | tools/call`).
//! 4. Immediately tear down any active tunnel when `enabled` flips `false`, `revoke-all` is called,
//!    or the host shuts down.
//! 5. Proxy grant list / mint / revoke / revoke-all requests to `auth.trygoat.ai/v1/mcp/grants*`
//!    using `reqwest` with `redirect::Policy::none()` and a 15s timeout, enforcing
//!    `confirmAutonomous == true` before minting `mcp:full` grants.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use goat2_host_kit::auth::{
    DEFAULT_REMOTE_MCP_AUTH_URL, DEFAULT_REMOTE_MCP_GATEWAY_URL, REMOTE_MCP_CONFIG_FILE,
    REMOTE_MCP_ENCRYPTION_NOTICE, RemoteMcpScope, redact_remote_mcp_tokens,
    validate_remote_mcp_base_url,
};
use goat2_host_mcp::RemoteMcpDispatcher;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::sync::watch;
use url::Url;

use crate::api::{McpHost, RemoteMcpHttpError};

#[path = "remote_mcp_ws_loop.rs"]
mod ws_loop;

/// Maximum concurrent in-flight Remote MCP requests per host (`#363`).
pub const REMOTE_MCP_MAX_IN_FLIGHT: usize = 4;
pub(super) const REMOTE_MCP_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const AUTH_PROXY_TIMEOUT: Duration = Duration::from_secs(15);
const PEN_STATUS_TIMEOUT: Duration = Duration::from_secs(2);
const PEN_ANSWER_CAP: u64 = 64 * 1024;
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
    http: reqwest::Client,
    runtime: Arc<Mutex<RuntimeSlot>>,
    overrides: Arc<Mutex<RemoteMcpTestOverrides>>,
}

impl RemoteMcpController {
    pub fn new(data_dir: PathBuf) -> Self {
        let config = load_config_from_disk(&data_dir).unwrap_or_default();
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(AUTH_PROXY_TIMEOUT)
            .build()
            .expect("build remote mcp reqwest client");
        Self {
            data_dir,
            http,
            runtime: Arc::new(Mutex::new(RuntimeSlot {
                config,
                state: RemoteMcpTunnelState::Off,
                last_error: None,
                shutdown_tx: None,
                task: None,
                generation: 0,
            })),
            overrides: Arc::new(Mutex::new(RemoteMcpTestOverrides::default())),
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

    /// Immediately tear down any active outbound WS tunnel (used on `enabled: false`, `revoke-all`,
    /// and `Host::shutdown`).
    pub fn stop_tunnel(&self) {
        let (tx, task) = {
            let mut slot = self.runtime.lock().unwrap_or_else(|p| p.into_inner());
            slot.generation = slot.generation.wrapping_add(1);
            slot.state = RemoteMcpTunnelState::Off;
            slot.last_error = None;
            (slot.shutdown_tx.take(), slot.task.take())
        };
        if let Some(tx) = tx {
            let _ = tx.send(true);
        }
        if let Some(task) = task {
            task.abort();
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

        let mut next = self.config();
        if let Some(enabled_val) = obj.get("enabled") {
            next.enabled = enabled_val.as_bool().ok_or_else(|| {
                RemoteMcpHttpError::bad_request("invalid_enabled", "'enabled' must be a boolean.")
            })?;
        }
        if let Some(scope_val) = obj.get("defaultScope") {
            let scope_str = scope_val.as_str().ok_or_else(|| {
                RemoteMcpHttpError::bad_request(
                    "invalid_scope",
                    "'defaultScope' must be a valid Remote MCP scope string.",
                )
            })?;
            next.default_scope = RemoteMcpScope::parse(scope_str).ok_or_else(|| {
                RemoteMcpHttpError::bad_request(
                    "invalid_scope",
                    "defaultScope must be 'mcp:read', 'mcp:read mcp:act', or 'mcp:full'.",
                )
            })?;
        }
        if let Some(gw_val) = obj.get("gatewayUrl") {
            let gw_str = gw_val.as_str().ok_or_else(|| {
                RemoteMcpHttpError::bad_request(
                    "invalid_gateway_url",
                    "'gatewayUrl' must be a string.",
                )
            })?;
            next.gateway_url = validate_remote_mcp_base_url(gw_str)
                .map_err(|msg| RemoteMcpHttpError::bad_request("invalid_gateway_url", msg))?;
        }

        write_config_atomic_0600(&self.data_dir, &next).map_err(|err| {
            RemoteMcpHttpError::new(
                500,
                "config_persist_failed",
                format!("Failed to persist Remote MCP configuration: {err}"),
            )
        })?;

        {
            let mut slot = self.runtime.lock().unwrap_or_else(|p| p.into_inner());
            slot.config = next;
        }
        self.reconcile_tunnel(host);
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

        let resp = self
            .http
            .post(&endpoint)
            .bearer_auth(&token)
            .json(&req_payload)
            .send()
            .await
            .map_err(|err| {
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

        let resp = self
            .http
            .post(&endpoint)
            .bearer_auth(&token)
            .json(&json!({}))
            .send()
            .await
            .map_err(|err| {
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
        // 1. Immediately disable & tear down the active outbound WS bridge first so no further
        //    requests can arrive even if the upstream HTTP revoke takes time or fails.
        self.stop_tunnel();
        let mut next = self.config();
        next.enabled = false;
        write_config_atomic_0600(&self.data_dir, &next).map_err(|err| {
            RemoteMcpHttpError::new(
                500,
                "config_persist_failed",
                format!("Failed to persist disabled Remote MCP state: {err}"),
            )
        })?;
        {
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
        let resp = self
            .http
            .post(&endpoint)
            .bearer_auth(&token)
            .json(&json!({ "nodeId": node_id }))
            .send()
            .await
            .map_err(|err| {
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

    async fn fetch_grants_best_effort(&self, node_id: &str, token: &str) -> Vec<Value> {
        let auth_url = self.resolve_auth_url();
        let Ok(mut url) = Url::parse(&format!("{auth_url}/v1/mcp/grants")) else {
            return Vec::new();
        };
        url.query_pairs_mut().append_pair("nodeId", node_id);
        let Ok(resp) = self.http.get(url).bearer_auth(token).send().await else {
            return Vec::new();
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

fn load_config_from_disk(data_dir: &Path) -> Option<RemoteMcpConfig> {
    let path = data_dir.join(REMOTE_MCP_CONFIG_FILE);
    let raw = fs::read_to_string(path).ok()?;
    let mut cfg: RemoteMcpConfig = serde_json::from_str(&raw).ok()?;
    if validate_remote_mcp_base_url(&cfg.gateway_url).is_err() {
        cfg.gateway_url = default_gateway_url();
    }
    Some(cfg)
}

pub(crate) fn write_config_atomic_0600(
    data_dir: &Path,
    config: &RemoteMcpConfig,
) -> std::io::Result<()> {
    fs::create_dir_all(data_dir)?;
    let encoded = serde_json::to_vec_pretty(config)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    let tmp_path = data_dir.join(format!(
        ".{REMOTE_MCP_CONFIG_FILE}.tmp.{}",
        uuid::Uuid::new_v4()
    ));
    let target_path = data_dir.join(REMOTE_MCP_CONFIG_FILE);

    #[cfg(unix)]
    let mut file = {
        use std::os::unix::fs::OpenOptionsExt as _;
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp_path)?
    };
    #[cfg(not(unix))]
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_path)?;

    let write_res = (|| -> std::io::Result<()> {
        file.write_all(&encoded)?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    drop(file);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o600))?;
    }

    if let Err(err) = fs::rename(&tmp_path, &target_path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    Ok(())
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
    let path = data_dir.join("pen").join("entitlement.token");
    let raw = fs::read_to_string(path).ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 16 * 1024 {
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

async fn read_json_bounded(resp: reqwest::Response) -> Option<Value> {
    let bytes = resp.bytes().await.ok()?;
    if bytes.len() > 1024 * 1024 {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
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
