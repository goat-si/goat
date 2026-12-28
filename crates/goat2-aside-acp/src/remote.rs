//! Official Aside Remote Control API client (`ASIDE_API_TOKEN` + `ASIDE_API_URL`).
//!
//! Uses only the official cloud relay endpoints:
//! - `GET /remote/hosts`
//! - `GET /billing/v2/subscription`
//! - `POST /remote/hosts/:hostId/trpc/<allowlistedProcedure>`
//! - `WS /remote/hosts/:hostId/bayside/sessions/:sessionId` (in `remote_stream.rs`)
//!
//! Every request, the WebSocket upgrade too, carries the token in its `Authorization` header.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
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
    "models.listAvailable",
    "projects.list",
    "sessions.archive",
    "sessions.create",
    "sessions.get",
    "sessions.interrupt",
    "sessions.rejectSuspension",
    "sessions.resolveSuspension",
    "sessions.update",
    "settings.listFolderGrants",
    "settings.revokeFolderGrant",
];

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteHostInfo {
    pub id: String,
    #[serde(default)]
    pub device_name: Option<String>,
    #[serde(default)]
    pub online: bool,
    #[serde(default)]
    pub remote_control_enabled: bool,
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
}

#[derive(Clone)]
pub struct RemoteControlClient {
    http: reqwest::Client,
    api_url: String,
    token: Arc<String>,
    preferred_host: Option<String>,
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
        })
    }

    /// Fetch official Aside plan and weekly credit remaining percent.
    pub async fn fetch_usage(&self) -> Option<AsideUsageSummary> {
        let url = format!("{}/billing/v2/subscription", self.api_url);
        let resp = self
            .http
            .get(&url)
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

    /// Discover the target online Remote Control host ID.
    pub async fn discover_host_id(&self) -> Result<String, AsideError> {
        let url = format!("{}/remote/hosts", self.api_url);
        let resp = self
            .http
            .get(&url)
            .bearer_auth(self.token.as_str())
            .send()
            .await
            .map_err(|e| AsideError::remote_unavailable("NETWORK", e.to_string()))?;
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
                .and_then(Value::as_str)
                .unwrap_or("Failed to list Aside remote hosts");
            return Err(AsideError::remote_unavailable(code, msg));
        }
        let hosts: Vec<RemoteHostInfo> = body
            .get("hosts")
            .cloned()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();

        if let Some(pref) = self.preferred_host.as_deref()
            && pref != "local"
            && pref != "remote"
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
        if let Some(first) = online.first() {
            return Ok(first.id.clone());
        }
        Err(AsideError::remote_unavailable(
            "NO_ONLINE_HOST",
            "No online Aside host with Remote Control enabled was found.",
        ))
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
        let url = format!("{}/remote/hosts/{host_id}/trpc/{procedure}", self.api_url);
        let resp = self
            .http
            .post(&url)
            .bearer_auth(self.token.as_str())
            .json(&input)
            .send()
            .await
            .map_err(|e| AsideError::remote_unavailable("NETWORK", e.to_string()))?;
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
            if matches!(
                code,
                "PAYMENT_REQUIRED"
                    | "HOST_DISABLED"
                    | "HOST_OFFLINE"
                    | "HOST_FORBIDDEN"
                    | "UNAUTHORIZED"
            ) {
                return Err(AsideError::remote_unavailable(code, msg));
            }
            return Err(AsideError::classify(msg));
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
        let mut parsed = Url::parse(&self.api_url)
            .map_err(|e| AsideError::internal(format!("invalid ASIDE_API_URL: {e}")))?;
        let ws_scheme = match parsed.scheme() {
            "https" => "wss",
            "http" => "ws",
            other => other,
        }
        .to_owned();
        parsed
            .set_scheme(&ws_scheme)
            .map_err(|_| AsideError::internal("failed converting ASIDE_API_URL scheme to ws"))?;
        parsed.set_path(&format!(
            "/remote/hosts/{host_id}/bayside/sessions/{session_id}"
        ));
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
            model: "opencodex/gpt-6.1-terra".to_owned(),
            effort: "ultrabrowse".to_owned(),
            speed: "ultrafast".to_owned(),
            mode: "full-access".to_owned(),
        };
        let wire = build_remote_model_selection(&sel).expect("wire model");
        assert_eq!(wire["provider"], "opencodex");
        assert_eq!(wire["modelId"], "gpt-6.1-terra");
        assert_eq!(wire["thinkingLevel"], "max");
        assert_eq!(wire["speed"], "ultrafast");
    }
}
