//! Official Aside Remote Control API client (`ASIDE_API_TOKEN` + `ASIDE_API_URL`).
//!
//! Uses only the official cloud relay endpoints:
//! - `GET /remote/hosts`
//! - `GET /billing/v2/subscription`
//! - `POST /remote/hosts/:hostId/trpc/<allowlistedProcedure>`
//! - `WS /remote/hosts/:hostId/bayside/sessions/:sessionId` (in `remote_stream.rs`)
//!
//! Every request, the WebSocket upgrade too, carries the token in its `Authorization` header.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_secret_redaction::{redact_exact_needles, replacement};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::sync::{mpsc, oneshot, watch};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::handshake::client::Request;
use tokio_tungstenite::tungstenite::http::{HeaderValue, header::AUTHORIZATION};
use url::Url;

use crate::catalog::{
    AsideCatalog, EFFORT_ULTRABROWSE, MODE_FULL_ACCESS, MODE_GUARD, SPEED_STANDARD,
    SessionSelection, split_provider_model,
};
use crate::config::AsideAcpConfig;
use crate::errors::AsideError;
use crate::media::Image;
use crate::steer::SteerIntake;
use crate::usage::AsideUsageSummary;

/// Longest wait of the catalog probe for Remote Control and for its billing reply, which can take 15 s. The
/// CLI's turn comes after it (cli.rs), inside the host's check (goat2-engine-acp probe_aside.rs).
const PROBE_TIMEOUT: Duration = Duration::from_secs(17);

/// The host procedures this bridge may call; [RemoteControlClient::trpc_call] refuses every other one.
const ALLOWED_PROCEDURES: &[&str] = &[
    "agents.list",
    "models.listAvailable",
    "projects.list",
    "sessions.archive",
    "sessions.create",
    "sessions.get",
    "sessions.interrupt",
    "sessions.rejectSuspension",
    "sessions.resolveSuspension",
    "sessions.update",
    "settings.listAppGrants",
    "settings.listFolderGrants",
    "settings.revokeAppGrant",
    "settings.revokeFolderGrant",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteHostInfo {
    pub id: String,
    #[serde(default)]
    pub device_name: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_lenient_opt_string"
    )]
    pub hostname: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_lenient_opt_bool"
    )]
    pub is_local: Option<bool>,
    #[serde(default)]
    pub online: bool,
    #[serde(default)]
    pub remote_control_enabled: bool,
}

fn deserialize_lenient_opt_string<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Option::<Value>::deserialize(deserializer)?.and_then(|v| v.as_str().map(str::to_owned)))
}

fn deserialize_lenient_opt_bool<'de, D>(deserializer: D) -> Result<Option<bool>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Option::<Value>::deserialize(deserializer)?.and_then(|v| v.as_bool()))
}

#[path = "remote_grants.rs"]
mod grants;
pub use grants::{
    AppGrant, FolderGrant, validate_agent_id, validate_folder_grant_id, validate_folder_grant_path,
    validate_grant_id,
};

#[path = "remote_locality.rs"]
mod locality;
pub(crate) use locality::HostLocality;
use locality::{CachedHostLocality, LocalMachineIdentity, resolve_local_host_id};

const MAX_PATH_SEGMENT_LEN: usize = 128;

/// Strictly validate a single URL path segment (`host_id`, `session_id`) before URL assembly.
pub fn validate_path_segment<'a>(label: &str, raw: &'a str) -> Result<&'a str, AsideError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() != raw.len()
        || trimmed.len() > MAX_PATH_SEGMENT_LEN
        || trimmed == "."
        || trimmed == ".."
        || trimmed.contains("..")
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err(AsideError::invalid_selection(format!(
            "Invalid {label}: must be a single safe path segment."
        )));
    }
    Ok(trimmed)
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AsideProjectInfo {
    pub id: String,
    pub name: String,
    pub workspace_path: String,
}

/// Callback channel used when a Remote Control turn suspends for approval or user input.
#[derive(Debug)]
pub enum SuspensionRequest {
    Permission {
        session_id: String,
        tool_call_id: String,
        title: String,
        raw_input: Value,
        reply: oneshot::Sender<Option<String>>,
    },
    Question {
        session_id: String,
        message: String,
        questions: Vec<Value>,
        reply: oneshot::Sender<Option<Value>>,
    },
}

/// Parameters for executing a single streaming Remote Control turn.
pub struct RemoteTurnRequest<'a> {
    pub host_id: &'a str,
    pub acp_session_id: &'a str,
    pub aside_session_id: &'a str,
    pub prompt: &'a str,
    pub(crate) images: &'a [Image],
    /// The context window of the model in tokens, when Aside named it.
    pub context_window: Option<u64>,
    pub cancel_rx: watch::Receiver<bool>,
    pub updates_tx: mpsc::UnboundedSender<Value>,
    pub suspensions_tx: mpsc::UnboundedSender<SuspensionRequest>,
    pub(crate) steers: SteerIntake,
    /// Whether `host_id` is confirmed to be this local machine (gates attaching `goatTurn`).
    pub(crate) confirmed_local: bool,
}

#[derive(Clone)]
pub struct RemoteControlClient {
    http: reqwest::Client,
    api_url: String,
    token: Arc<String>,
    preferred_host: Option<String>,
    host_locality: Arc<Mutex<CachedHostLocality>>,
    host_agent_ids: Arc<Mutex<HashMap<String, String>>>,
    generic_name_warned: Arc<AtomicBool>,
    #[cfg(test)]
    local_identity_probe: Option<Arc<dyn Fn() -> LocalMachineIdentity + Send + Sync>>,
}

impl RemoteControlClient {
    pub fn from_config(cfg: &AsideAcpConfig) -> Option<Self> {
        let token = cfg.active_token()?;
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .build()
            .ok()?;
        Some(Self {
            http,
            api_url: cfg.api_url.trim_end_matches('/').to_owned(),
            token: Arc::new(token.to_owned()),
            preferred_host: cfg.host.clone(),
            host_locality: Arc::new(Mutex::new(CachedHostLocality::default())),
            host_agent_ids: Arc::new(Mutex::new(HashMap::new())),
            generic_name_warned: Arc::new(AtomicBool::new(false)),
            #[cfg(test)]
            local_identity_probe: None,
        })
    }

    fn build_api_url(&self, segments: &[&str]) -> Result<Url, AsideError> {
        let mut parsed = Url::parse(&self.api_url).map_err(|e| {
            AsideError::internal(redact_exact_needles(
                &format!("invalid ASIDE_API_URL: {e}"),
                &[self.token.as_str()],
                replacement(),
            ))
        })?;
        {
            let mut path = parsed
                .path_segments_mut()
                .map_err(|_| AsideError::internal("ASIDE_API_URL cannot be a base URL"))?;
            path.pop_if_empty();
            for segment in segments {
                path.push(segment);
            }
        }
        Ok(parsed)
    }

    /// Fetch official Aside plan and weekly credit remaining percent.
    pub async fn fetch_usage(&self) -> Option<AsideUsageSummary> {
        let url = self
            .build_api_url(&["billing", "v2", "subscription"])
            .ok()?;
        let resp = self
            .http
            .get(url)
            .bearer_auth(self.token.as_str())
            .send()
            .await
            .ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let body: Value = resp.json().await.ok()?;
        Some(AsideUsageSummary::from_subscription(&body))
    }

    /// List official Remote Control hosts for the authenticated token.
    pub async fn list_hosts(&self) -> Result<Vec<RemoteHostInfo>, AsideError> {
        let url = self.build_api_url(&["remote", "hosts"])?;
        let resp = self
            .http
            .get(url)
            .bearer_auth(self.token.as_str())
            .send()
            .await
            .map_err(|e| {
                AsideError::remote_unavailable(
                    "NETWORK",
                    redact_exact_needles(&e.to_string(), &[self.token.as_str()], replacement()),
                )
            })?;
        let status = resp.status();
        let body: Value = resp.json().await.unwrap_or(Value::Null);
        if !status.is_success() {
            let code =
                body.get("code")
                    .and_then(Value::as_str)
                    .unwrap_or(if status.as_u16() == 401 {
                        "UNAUTHORIZED"
                    } else {
                        "HTTP_ERROR"
                    });
            let msg = body
                .get("error")
                .or_else(|| body.get("message"))
                .and_then(Value::as_str)
                .unwrap_or("Failed to list Aside remote hosts");
            return Err(AsideError::remote_unavailable(
                code,
                redact_exact_needles(msg, &[self.token.as_str()], replacement()),
            ));
        }
        let hosts: Vec<RemoteHostInfo> = body
            .get("hosts")
            .cloned()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        let local = self.probe_local_identity_async().await;
        self.record_host_locality_with(&hosts, &local);
        self.record_host_agent_ids_from_value(&body);
        Ok(hosts)
    }

    /// Select the target online Remote Control host ID from a previously fetched host list.
    pub fn resolve_host_id_from(&self, hosts: &[RemoteHostInfo]) -> Result<String, AsideError> {
        let local = self.probe_local_identity();
        self.record_host_locality_with(hosts, &local);
        self.resolve_host_id_with(hosts, &local)
    }

    fn resolve_host_id_with(
        &self,
        hosts: &[RemoteHostInfo],
        local: &LocalMachineIdentity,
    ) -> Result<String, AsideError> {
        if let Some(pref) = self.preferred_host.as_deref().map(str::trim)
            && !pref.is_empty()
            && !pref.eq_ignore_ascii_case("local")
            && !pref.eq_ignore_ascii_case("remote")
        {
            if let Some(found) = hosts.iter().find(|h| {
                h.id == pref
                    || h.device_name
                        .as_deref()
                        .is_some_and(|n| n.eq_ignore_ascii_case(pref))
            }) {
                if !found.remote_control_enabled {
                    return Err(AsideError::remote_unavailable(
                        "HOST_DISABLED",
                        "Remote Control is disabled on the configured Aside host.",
                    ));
                }
                if !found.online {
                    return Err(AsideError::remote_unavailable(
                        "HOST_OFFLINE",
                        "The configured Aside host is currently offline.",
                    ));
                }
                validate_path_segment("host_id", &found.id)?;
                return Ok(found.id.clone());
            }
            return Err(AsideError::remote_unavailable(
                "HOST_FORBIDDEN",
                format!("Configured Aside host '{pref}' was not found."),
            ));
        }

        let online: Vec<&RemoteHostInfo> = hosts
            .iter()
            .filter(|h| h.online && h.remote_control_enabled)
            .collect();
        if self.prefers_local_host() {
            return resolve_local_host_id(hosts, &online, local);
        }
        if let Some(first) = online.first() {
            validate_path_segment("host_id", &first.id)?;
            return Ok(first.id.clone());
        }
        Err(AsideError::remote_unavailable(
            "NO_ONLINE_HOST",
            "No online Aside host with Remote Control enabled was found.",
        ))
    }

    fn prefers_local_host(&self) -> bool {
        self.preferred_host
            .as_deref()
            .is_some_and(|pref| pref.trim().eq_ignore_ascii_case("local"))
    }

    /// Discover the target online Remote Control host ID.
    pub async fn discover_host_id(&self) -> Result<String, AsideError> {
        let hosts = self.list_hosts().await?;
        let err = match self.resolve_host_id_from(&hosts) {
            Ok(id) => return Ok(id),
            Err(err) => err,
        };
        if self.prefers_local_host() && !self.cached_locality_is_complete() {
            let local = self.force_reprobe_local_identity_async().await;
            self.record_host_locality_with(&hosts, &local);
            return self.resolve_host_id_with(&hosts, &local);
        }
        Err(err)
    }

    /// Invoke an allowlisted Remote Control tRPC procedure ([ALLOWED_PROCEDURES]).
    pub async fn trpc_call(
        &self,
        host_id: &str,
        procedure: &str,
        input: Value,
    ) -> Result<Value, AsideError> {
        if !ALLOWED_PROCEDURES.contains(&procedure) {
            return Err(AsideError::remote_unavailable(
                "PROCEDURE_NOT_ALLOWED",
                "This Remote Control procedure is not allowed.",
            ));
        }
        let host_id = validate_path_segment("host_id", host_id)?;
        let url = self.build_api_url(&["remote", "hosts", host_id, "trpc", procedure])?;
        let resp = self
            .http
            .post(url)
            .bearer_auth(self.token.as_str())
            .json(&input)
            .send()
            .await
            .map_err(|e| {
                AsideError::remote_unavailable(
                    "NETWORK",
                    redact_exact_needles(&e.to_string(), &[self.token.as_str()], replacement()),
                )
            })?;
        let status = resp.status();
        let body: Value = resp.json().await.unwrap_or(Value::Null);
        if !status.is_success() {
            let code = body
                .get("code")
                .and_then(Value::as_str)
                .unwrap_or("TRPC_ERROR");
            let msg = body
                .get("error")
                .or_else(|| body.get("message"))
                .and_then(Value::as_str)
                .unwrap_or("Remote Control RPC error");
            let scrubbed = redact_exact_needles(msg, &[self.token.as_str()], replacement());
            if matches!(
                code,
                "PAYMENT_REQUIRED"
                    | "HOST_DISABLED"
                    | "HOST_OFFLINE"
                    | "HOST_FORBIDDEN"
                    | "UNAUTHORIZED"
            ) {
                return Err(AsideError::remote_unavailable(code, scrubbed));
            }
            return Err(AsideError::classify(&scrubbed));
        }
        Ok(body.get("result").cloned().unwrap_or(body))
    }

    /// Probe live dynamic models and billing usage over official Remote Control.
    pub async fn probe_catalog(&self) -> Result<(String, AsideCatalog), AsideError> {
        let models = async {
            let read = async {
                let host_id = self.discover_host_id().await?;
                let models = self
                    .trpc_call(&host_id, "models.listAvailable", json!({}))
                    .await?;
                Ok((host_id, models))
            };
            tokio::time::timeout(PROBE_TIMEOUT, read)
                .await
                .unwrap_or_else(|_| {
                    Err(AsideError::remote_unavailable(
                        "NETWORK",
                        "Aside Remote Control did not answer in time.",
                    ))
                })
        };
        // Billing needs no host, so it is read beside the models; without it the catalog still stands.
        let usage = async {
            Ok(tokio::time::timeout(PROBE_TIMEOUT, self.fetch_usage())
                .await
                .ok()
                .flatten())
        };
        let ((host_id, models_val), usage) = tokio::try_join!(models, usage)?;
        let Some(models_slice) = models_val.as_array().map(Vec::as_slice) else {
            return Err(AsideError::remote_unavailable(
                "INVALID_MODELS",
                "Aside Remote Control returned an unexpected models payload.",
            ));
        };
        if models_slice.is_empty() {
            return Err(AsideError::remote_unavailable(
                "EMPTY_MODELS",
                "Aside Remote Control returned no available models.",
            ));
        }
        let catalog = AsideCatalog::from_remote_models(models_slice, usage);
        if !catalog.catalog_verified {
            return Err(AsideError::remote_unavailable(
                "EMPTY_MODELS",
                "Aside Remote Control returned no usable models.",
            ));
        }
        Ok((host_id, catalog))
    }

    /// Resolve a thread `cwd` against Aside's registered projects (`projects.list`),
    /// returning `(matched_project_id, working_dirs)` for `sessions.create`.
    pub async fn resolve_cwd_binding(
        &self,
        host_id: &str,
        cwd: &str,
    ) -> (Option<String>, Vec<String>) {
        let trimmed = cwd.trim();
        if trimmed.is_empty() {
            return (None, Vec::new());
        }
        let working_dirs = vec![trimmed.to_owned()];
        let Ok(raw) = self.trpc_call(host_id, "projects.list", json!({})).await else {
            return (None, working_dirs);
        };
        let projects: Vec<AsideProjectInfo> = serde_json::from_value(raw).unwrap_or_default();
        let target_canon = canonical_or_plain(trimmed);
        let matched = projects
            .into_iter()
            .find(|p| canonical_or_plain(&p.workspace_path) == target_canon)
            .map(|p| p.id);
        (matched, working_dirs)
    }

    /// Create an Aside session bound to `projectId` (when matched) and `runtimeConfig.workingDirs`.
    pub async fn create_session(
        &self,
        host_id: &str,
        project_id: Option<&str>,
        working_dirs: &[String],
        selection: &SessionSelection,
    ) -> Result<String, AsideError> {
        let mut input = Map::new();
        if let Some(pid) = project_id {
            input.insert("projectId".to_owned(), json!(pid));
        }
        input.insert(
            "permissionMode".to_owned(),
            json!(if selection.mode == MODE_GUARD {
                MODE_GUARD
            } else {
                MODE_FULL_ACCESS
            }),
        );
        if let Some(model_obj) = build_remote_model_selection(selection) {
            input.insert("model".to_owned(), model_obj);
        }
        let mut runtime_cfg = Map::new();
        if !working_dirs.is_empty() {
            runtime_cfg.insert("workingDirs".to_owned(), json!(working_dirs));
        }
        if selection.effort == EFFORT_ULTRABROWSE {
            runtime_cfg.insert("proactiveMode".to_owned(), json!(true));
        }
        if !runtime_cfg.is_empty() {
            input.insert("runtimeConfig".to_owned(), Value::Object(runtime_cfg));
        }
        let session = self
            .trpc_call(host_id, "sessions.create", Value::Object(input))
            .await?;
        session
            .get("id")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| AsideError::internal("sessions.create response omitted session id"))
    }

    /// Update an existing Aside session in-place between turns (model, effort, speed, mode, workingDirs).
    pub async fn update_session(
        &self,
        host_id: &str,
        session_id: &str,
        selection: &SessionSelection,
        working_dirs: Option<&[String]>,
    ) -> Result<(), AsideError> {
        let mut input = Map::new();
        input.insert("sessionId".to_owned(), json!(session_id));
        input.insert(
            "permissionMode".to_owned(),
            json!(if selection.mode == MODE_GUARD {
                MODE_GUARD
            } else {
                MODE_FULL_ACCESS
            }),
        );
        if let Some(model_obj) = build_remote_model_selection(selection) {
            input.insert("model".to_owned(), model_obj);
        }
        let mut runtime_cfg = Map::new();
        runtime_cfg.insert(
            "proactiveMode".to_owned(),
            json!(selection.effort == EFFORT_ULTRABROWSE),
        );
        if let Some(dirs) = working_dirs
            && !dirs.is_empty()
        {
            runtime_cfg.insert("workingDirs".to_owned(), json!(dirs));
        }
        input.insert("runtimeConfig".to_owned(), Value::Object(runtime_cfg));
        self.trpc_call(host_id, "sessions.update", Value::Object(input))
            .await
            .map(|_| ())
    }

    pub async fn get_session(&self, host_id: &str, session_id: &str) -> Result<Value, AsideError> {
        self.trpc_call(host_id, "sessions.get", json!({ "sessionId": session_id }))
            .await
    }

    pub async fn interrupt_session(
        &self,
        host_id: &str,
        session_id: &str,
    ) -> Result<(), AsideError> {
        self.trpc_call(
            host_id,
            "sessions.interrupt",
            json!({ "sessionId": session_id }),
        )
        .await
        .map(|_| ())
    }

    pub async fn archive_session(&self, host_id: &str, session_id: &str) -> Result<(), AsideError> {
        self.trpc_call(
            host_id,
            "sessions.archive",
            json!({ "sessionId": session_id }),
        )
        .await
        .map(|_| ())
    }

    pub async fn resolve_suspension(
        &self,
        host_id: &str,
        session_id: &str,
        tool_call_id: &str,
        suspension_id: Option<&str>,
        request_id: Option<&str>,
        response: Value,
    ) -> Result<(), AsideError> {
        let mut body = Map::new();
        body.insert("sessionId".to_owned(), json!(session_id));
        body.insert("toolCallId".to_owned(), json!(tool_call_id));
        if let Some(sid) = suspension_id {
            body.insert("suspensionId".to_owned(), json!(sid));
        }
        if let Some(rid) = request_id {
            body.insert("requestId".to_owned(), json!(rid));
        }
        body.insert("response".to_owned(), response);
        self.trpc_call(host_id, "sessions.resolveSuspension", Value::Object(body))
            .await
            .map(|_| ())
    }

    pub async fn reject_suspension(
        &self,
        host_id: &str,
        session_id: &str,
        tool_call_id: &str,
        suspension_id: Option<&str>,
        request_id: Option<&str>,
        error: &str,
    ) -> Result<(), AsideError> {
        let mut body = Map::new();
        body.insert("sessionId".to_owned(), json!(session_id));
        body.insert("toolCallId".to_owned(), json!(tool_call_id));
        if let Some(sid) = suspension_id {
            body.insert("suspensionId".to_owned(), json!(sid));
        }
        if let Some(rid) = request_id {
            body.insert("requestId".to_owned(), json!(rid));
        }
        body.insert("error".to_owned(), json!(error));
        self.trpc_call(host_id, "sessions.rejectSuspension", Value::Object(body))
            .await
            .map(|_| ())
    }

    /// The upgrade request of a session's stream. The token stays out of its address, which proxies and
    /// errors can repeat.
    pub(crate) fn bayside_ws_request(
        &self,
        host_id: &str,
        session_id: &str,
    ) -> Result<Request, AsideError> {
        let host_id = validate_path_segment("host_id", host_id)?;
        let session_id = validate_path_segment("session_id", session_id)?;
        let mut parsed = self.build_api_url(&[
            "remote", "hosts", host_id, "bayside", "sessions", session_id,
        ])?;
        let ws_scheme = match parsed.scheme() {
            "https" => "wss",
            "http" => "ws",
            other => other,
        }
        .to_owned();
        parsed
            .set_scheme(&ws_scheme)
            .map_err(|_| AsideError::internal("failed converting ASIDE_API_URL scheme to ws"))?;
        let mut request = parsed
            .as_str()
            .into_client_request()
            .map_err(|e| AsideError::internal(format!("invalid Aside stream address: {e}")))?;
        let mut bearer = HeaderValue::try_from(format!("Bearer {}", self.token))
            .ok()
            .filter(|bearer| bearer.to_str().is_ok())
            .ok_or_else(|| {
                AsideError::auth("The Aside API token has characters no header can carry.")
            })?;
        bearer.set_sensitive(true);
        request.headers_mut().insert(AUTHORIZATION, bearer);
        Ok(request)
    }
}

pub fn build_remote_model_selection(selection: &SessionSelection) -> Option<Value> {
    let (provider, model_id) = split_provider_model(&selection.model)?;
    let thinking_level = if selection.effort == EFFORT_ULTRABROWSE {
        "max"
    } else {
        selection.effort.as_str()
    };
    let speed = if selection.speed.eq_ignore_ascii_case("default") || selection.speed.is_empty() {
        SPEED_STANDARD
    } else {
        selection.speed.as_str()
    };
    Some(json!({
        "provider": provider,
        "modelId": model_id,
        "thinkingLevel": thinking_level,
        "speed": speed
    }))
}

fn canonical_or_plain(path: &str) -> String {
    std::fs::canonicalize(Path::new(path))
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| path.trim_end_matches('/').to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_ultrabrowse_and_speed_to_remote_model_selection() {
        let sel = SessionSelection {
            model: "opencodex/gpt-6.1-terra".into(),
            effort: "ultrabrowse".into(),
            speed: "ultrafast".into(),
            mode: "full-access".into(),
        };
        let w = build_remote_model_selection(&sel).expect("wire");
        assert_eq!(
            w,
            json!({"provider":"opencodex","modelId":"gpt-6.1-terra","thinkingLevel":"max","speed":"ultrafast"})
        );
    }
}
