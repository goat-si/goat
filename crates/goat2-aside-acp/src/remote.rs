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
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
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

/// Normalized names that identify this local machine for confirming Remote Control locality.
#[derive(Debug, Clone, Default)]
struct LocalMachineIdentity {
    names: Vec<String>,
}

impl LocalMachineIdentity {
    fn current() -> &'static Self {
        static LOCAL: OnceLock<LocalMachineIdentity> = OnceLock::new();
        LOCAL.get_or_init(Self::detect)
    }

    #[cfg(test)]
    fn from_names(raw: &[&str]) -> Self {
        let mut names = Vec::new();
        for item in raw {
            if let Some(norm) = normalize_machine_name(item)
                && !names.contains(&norm)
            {
                names.push(norm);
            }
        }
        Self { names }
    }

    fn detect() -> Self {
        let mut names = Vec::new();
        let mut push = |raw: Option<String>| {
            if let Some(norm) = raw.as_deref().and_then(normalize_machine_name)
                && !names.contains(&norm)
            {
                names.push(norm);
            }
        };
        push(os_hostname());
        #[cfg(target_os = "macos")]
        {
            push(read_macos_scutil("LocalHostName"));
            push(read_macos_scutil("ComputerName"));
        }
        #[cfg(target_os = "linux")]
        {
            push(read_linux_pretty_hostname());
        }
        Self { names }
    }

    fn matches(&self, candidate: &str) -> bool {
        normalize_machine_name(candidate).is_some_and(|norm| self.names.contains(&norm))
    }
}

fn normalize_machine_name(raw: &str) -> Option<String> {
    let lower = raw.trim().trim_end_matches('.').to_lowercase();
    let stripped = lower.strip_suffix(".local").unwrap_or(&lower).trim();
    if stripped.is_empty() || is_generic_machine_name(stripped) {
        return None;
    }
    Some(stripped.to_owned())
}

fn is_generic_machine_name(normalized: &str) -> bool {
    matches!(
        normalized,
        "localhost"
            | "localhost.localdomain"
            | "127.0.0.1"
            | "::1"
            | "mac"
            | "macbook"
            | "macbook pro"
            | "macbook-pro"
            | "macbook air"
            | "macbook-air"
            | "imac"
            | "mac mini"
            | "mac-mini"
            | "mac studio"
            | "mac-studio"
            | "mac pro"
            | "mac-pro"
            | "desktop"
            | "laptop"
            | "pc"
            | "computer"
            | "unknown"
    )
}

fn os_hostname() -> Option<String> {
    #[cfg(unix)]
    {
        let mut buf = [0u8; 256];
        // SAFETY: `gethostname` writes at most `buf.len()` bytes into `buf`.
        if unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) } != 0 {
            return None;
        }
        let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
        let name = String::from_utf8_lossy(&buf[..end]).trim().to_owned();
        (!name.is_empty()).then_some(name)
    }
    #[cfg(windows)]
    {
        std::env::var("COMPUTERNAME")
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
    }
    #[cfg(not(any(unix, windows)))]
    {
        None
    }
}

#[cfg(target_os = "macos")]
fn read_macos_scutil(key: &str) -> Option<String> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::time::Instant;

    use goat2_engine_api::spawn_guard::{NoConsoleWindow, spawn_locked};

    let mut cmd = Command::new("/usr/sbin/scutil");
    cmd.no_console_window();
    cmd.args(["--get", key])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = spawn_locked(|| cmd.spawn()).ok()?;
    let deadline = Instant::now() + Duration::from_millis(500);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return None;
                }
                let mut out = String::new();
                child.stdout.take()?.read_to_string(&mut out).ok()?;
                let trimmed = out.trim();
                return (!trimmed.is_empty()).then(|| trimmed.to_owned());
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn read_linux_pretty_hostname() -> Option<String> {
    let raw = std::fs::read_to_string("/etc/machine-info").ok()?;
    for line in raw.lines() {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix("PRETTY_HOSTNAME=") else {
            continue;
        };
        let val = rest.trim();
        let unquoted = if val.len() >= 2
            && ((val.starts_with('"') && val.ends_with('"'))
                || (val.starts_with('\'') && val.ends_with('\'')))
        {
            &val[1..val.len() - 1]
        } else {
            val
        };
        let clean = unquoted.trim();
        if !clean.is_empty() {
            return Some(clean.to_owned());
        }
    }
    None
}

fn host_matches_local_name(host: &RemoteHostInfo, local: &LocalMachineIdentity) -> bool {
    if let Some(hostname) = host
        .hostname
        .as_deref()
        .filter(|value| normalize_machine_name(value).is_some())
    {
        return local.matches(hostname);
    }
    host.device_name
        .as_deref()
        .is_some_and(|name| local.matches(name))
}

/// Fail-closed check: true ONLY when `host` is confirmed to be THIS local machine.
///
/// Note: when `/remote/hosts` does not report a stable local host flag (`isLocal`), locality falls
/// back to a unique non-generic machine-name match against this host's OS hostname / friendly name.
fn is_host_confirmed_local_in(
    host: &RemoteHostInfo,
    all_hosts: &[RemoteHostInfo],
    preferred_host: Option<&str>,
    local: &LocalMachineIdentity,
) -> bool {
    if preferred_host.is_some_and(|pref| pref.trim().eq_ignore_ascii_case("remote")) {
        return false;
    }
    if host.is_local == Some(false) {
        return false;
    }
    let is_explicit_local = host.is_local == Some(true) || host.id.eq_ignore_ascii_case("local");
    let other_explicit_local = all_hosts.iter().any(|other| {
        other.id != host.id
            && (other.is_local == Some(true) || other.id.eq_ignore_ascii_case("local"))
    });
    if other_explicit_local {
        return false;
    }
    if is_explicit_local {
        // If the server also sent an explicit hostname, reject contradictory locality claims.
        if let Some(hostname) = host
            .hostname
            .as_deref()
            .filter(|value| !value.trim().is_empty())
            && !local.matches(hostname)
        {
            return false;
        }
        return true;
    }
    if !host_matches_local_name(host, local) {
        return false;
    }
    let matching_hosts = all_hosts
        .iter()
        .filter(|candidate| {
            candidate.is_local != Some(false) && host_matches_local_name(candidate, local)
        })
        .count();
    matching_hosts == 1
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderGrant {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grant_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub granted_at: Option<String>,
}

const MAX_PATH_SEGMENT_LEN: usize = 128;
const MAX_FOLDER_GRANT_PATH_BYTES: usize = 4096;
const MAX_FOLDER_GRANT_ID_LEN: usize = 256;
const MAX_FOLDER_GRANTS: usize = 256;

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

/// Strictly validate a folder grant path before sending it to `settings.revokeFolderGrant`.
/// Preserves the exact path string (including a meaningful trailing space in a directory name).
pub fn validate_folder_grant_path(raw: &str) -> Result<String, AsideError> {
    if raw.is_empty() || raw.trim().is_empty() || raw.len() > MAX_FOLDER_GRANT_PATH_BYTES {
        return Err(AsideError::invalid_selection(
            "Invalid folder grant path: must be non-empty and within 4096 bytes.",
        ));
    }
    if raw.contains('\0') || raw.chars().any(char::is_control) {
        return Err(AsideError::invalid_selection(
            "Invalid folder grant path: must not contain control characters.",
        ));
    }
    let is_windows_abs = raw.len() >= 3
        && raw.as_bytes()[0].is_ascii_alphabetic()
        && raw.as_bytes()[1] == b':'
        && matches!(raw.as_bytes()[2], b'\\' | b'/');
    let is_home_rel = raw == "~" || raw.starts_with("~/");
    let is_unix_abs = raw.starts_with('/');
    if !is_unix_abs && !is_home_rel && !is_windows_abs {
        return Err(AsideError::invalid_selection(
            "Invalid folder grant path: must be an absolute path or start with ~/.",
        ));
    }
    if raw.split(['/', '\\']).any(|segment| segment == "..") {
        return Err(AsideError::invalid_selection(
            "Invalid folder grant path: must not contain parent-directory traversal.",
        ));
    }
    Ok(raw.to_owned())
}

/// Strictly validate an optional folder grant identifier before forwarding to Remote Control.
pub fn validate_folder_grant_id(raw: &str) -> Result<String, AsideError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_FOLDER_GRANT_ID_LEN
        || trimmed.contains("..")
        || trimmed
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '/' | '\\' | '?' | '#'))
    {
        return Err(AsideError::invalid_selection("Invalid folder grant id."));
    }
    Ok(trimmed.to_owned())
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
    /// Confirmed locality of hosts seen via `/remote/hosts`, keyed by `host_id`.
    host_locality: Arc<Mutex<HashMap<String, bool>>>,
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
            host_locality: Arc::new(Mutex::new(HashMap::new())),
        })
    }

    fn record_host_locality(&self, hosts: &[RemoteHostInfo]) {
        let local = LocalMachineIdentity::current();
        let mut map = self
            .host_locality
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        map.clear();
        for host in hosts {
            let confirmed =
                is_host_confirmed_local_in(host, hosts, self.preferred_host.as_deref(), local);
            map.insert(host.id.clone(), confirmed);
        }
    }

    /// True ONLY when `host_id` is confirmed to be THIS local machine. Fails closed (`false`)
    /// when unconfirmed, remote, ambiguous, or unreachable.
    pub(crate) async fn is_host_confirmed_local(&self, host_id: &str) -> bool {
        if self
            .preferred_host
            .as_deref()
            .is_some_and(|pref| pref.trim().eq_ignore_ascii_case("remote"))
        {
            return false;
        }
        if let Some(&confirmed) = self
            .host_locality
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(host_id)
        {
            return confirmed;
        }
        if tokio::time::timeout(Duration::from_secs(5), self.list_hosts())
            .await
            .ok()
            .and_then(Result::ok)
            .is_none()
        {
            return false;
        }
        self.host_locality
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(host_id)
            .copied()
            .unwrap_or(false)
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
        self.record_host_locality(&hosts);
        Ok(hosts)
    }

    /// Select the target online Remote Control host ID from a previously fetched host list.
    pub fn resolve_host_id_from(&self, hosts: &[RemoteHostInfo]) -> Result<String, AsideError> {
        self.record_host_locality(hosts);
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
        if self
            .preferred_host
            .as_deref()
            .is_some_and(|pref| pref.trim().eq_ignore_ascii_case("local"))
        {
            let local = LocalMachineIdentity::current();
            if let Some(found) = online.iter().find(|h| {
                is_host_confirmed_local_in(h, hosts, self.preferred_host.as_deref(), local)
            }) {
                validate_path_segment("host_id", &found.id)?;
                return Ok(found.id.clone());
            }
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

    /// Discover the target online Remote Control host ID.
    pub async fn discover_host_id(&self) -> Result<String, AsideError> {
        let hosts = self.list_hosts().await?;
        self.resolve_host_id_from(&hosts)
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

    /// Read-only list of Aside folder grants via allowlisted `settings.listFolderGrants`.
    /// Returns `(grants, omitted_count)` and fails closed on unreadable/unexpected payload shapes.
    pub async fn list_folder_grants(
        &self,
        host_id: &str,
    ) -> Result<(Vec<FolderGrant>, usize), AsideError> {
        let raw = self
            .trpc_call(host_id, "settings.listFolderGrants", json!({}))
            .await?;
        parse_folder_grants(&raw)
    }

    /// Explicitly revoke one Aside folder grant via allowlisted `settings.revokeFolderGrant`.
    pub async fn revoke_folder_grant(
        &self,
        host_id: &str,
        path: &str,
        grant_id: Option<&str>,
    ) -> Result<(), AsideError> {
        let checked_path = validate_folder_grant_path(path)?;
        let mut body = Map::new();
        body.insert("path".to_owned(), json!(checked_path));
        if let Some(id) = grant_id.map(str::trim).filter(|s| !s.is_empty()) {
            let checked_id = validate_folder_grant_id(id)?;
            body.insert("id".to_owned(), json!(checked_id));
        }
        let reply = self
            .trpc_call(host_id, "settings.revokeFolderGrant", Value::Object(body))
            .await?;
        check_revoke_reply(&reply, self.token.as_str())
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

fn clean_opt_str(val: Option<&Value>, max_len: usize) -> Option<String> {
    val.and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= max_len && !s.chars().any(char::is_control))
        .map(str::to_owned)
}

fn check_revoke_reply(reply: &Value, token: &str) -> Result<(), AsideError> {
    if reply.is_null() {
        return Err(AsideError::remote_unavailable(
            "INVALID_REVOKE_RESPONSE",
            "Aside Remote Control returned an unreadable folder grant revocation response.",
        ));
    }
    if reply.as_bool() == Some(false) {
        return Err(AsideError::remote_unavailable(
            "REVOKE_REFUSED",
            "Aside Remote Control did not revoke the folder grant.",
        ));
    }
    if let Some(obj) = reply.as_object() {
        if let Some(err_val) = obj.get("error").filter(|v| !v.is_null()) {
            let msg = err_val
                .as_str()
                .or_else(|| err_val.get("message").and_then(Value::as_str))
                .unwrap_or("Aside Remote Control refused folder grant revocation.");
            return Err(AsideError::classify(&redact_exact_needles(
                msg,
                &[token],
                replacement(),
            )));
        }
        for flag in ["revoked", "ok", "success"] {
            if obj.get(flag).and_then(Value::as_bool) == Some(false) {
                return Err(AsideError::remote_unavailable(
                    "REVOKE_REFUSED",
                    "Aside Remote Control did not revoke the folder grant.",
                ));
            }
        }
    }
    Ok(())
}

fn parse_folder_grants(raw: &Value) -> Result<(Vec<FolderGrant>, usize), AsideError> {
    let items = raw
        .as_array()
        .or_else(|| raw.get("grants").and_then(Value::as_array))
        .or_else(|| raw.get("folders").and_then(Value::as_array))
        .or_else(|| raw.get("items").and_then(Value::as_array));
    let Some(items) = items else {
        return Err(AsideError::remote_unavailable(
            "INVALID_FOLDER_GRANTS",
            "Aside Remote Control returned an unexpected folder grants payload.",
        ));
    };
    let mut out = Vec::new();
    let mut omitted = items.len().saturating_sub(MAX_FOLDER_GRANTS);
    for entry in items.iter().take(MAX_FOLDER_GRANTS) {
        if let Some(path_str) = entry.as_str() {
            if let Ok(path) = validate_folder_grant_path(path_str) {
                out.push(FolderGrant {
                    path,
                    grant_id: None,
                    label: None,
                    scope: None,
                    granted_at: None,
                });
            } else {
                omitted += 1;
            }
            continue;
        }
        let Some(obj) = entry.as_object() else {
            omitted += 1;
            continue;
        };
        let raw_path = obj
            .get("path")
            .or_else(|| obj.get("folderPath"))
            .or_else(|| obj.get("directory"))
            .and_then(Value::as_str);
        let Some(Ok(path)) = raw_path.map(validate_folder_grant_path) else {
            omitted += 1;
            continue;
        };
        let grant_id = obj
            .get("id")
            .or_else(|| obj.get("grantId"))
            .and_then(Value::as_str)
            .and_then(|s| validate_folder_grant_id(s).ok());
        let label = clean_opt_str(obj.get("label").or_else(|| obj.get("name")), 128);
        let scope = clean_opt_str(
            obj.get("scope")
                .or_else(|| obj.get("access"))
                .or_else(|| obj.get("mode")),
            64,
        );
        let granted_at = clean_opt_str(obj.get("grantedAt").or_else(|| obj.get("createdAt")), 64);
        out.push(FolderGrant {
            path,
            grant_id,
            label,
            scope,
            granted_at,
        });
    }
    Ok((out, omitted))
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

    #[test]
    fn check_revoke_reply_scrubs_opaque_token_and_diagnostic_secrets() {
        let token = "opaque_revoke_tok_4455";
        let reply = json!({
            "error": format!("401 Unauthorized for {token} with Bearer abcdefgh12345678")
        });
        let err = check_revoke_reply(&reply, token).unwrap_err();
        let msg = err.to_string();
        assert!(!msg.contains(token), "{msg}");
        assert!(!msg.contains("abcdefgh12345678"), "{msg}");
        assert_eq!(
            msg,
            "401 Unauthorized for [REDACTED] with Bearer [REDACTED]"
        );
    }

    #[test]
    fn host_locality_confirmation_is_strict_and_fail_closed() {
        let local = LocalMachineIdentity::from_names(&["juns-studio.local", "Jun's Mac Studio"]);
        let host = |id: &str,
                    device_name: Option<&str>,
                    hostname: Option<&str>,
                    is_local: Option<bool>| RemoteHostInfo {
            id: id.to_owned(),
            device_name: device_name.map(str::to_owned),
            hostname: hostname.map(str::to_owned),
            is_local,
            online: true,
            remote_control_enabled: true,
        };

        // Matching deviceName (case-insensitive, .local stripped) uniquely confirms local.
        let remote = host("host-r", Some("office-mac"), None, None);
        let mine = host("host-l", Some("juns-studio"), None, None);
        let pair = [remote.clone(), mine.clone()];
        assert!(is_host_confirmed_local_in(&mine, &pair, None, &local));
        assert!(!is_host_confirmed_local_in(&remote, &pair, None, &local));

        // Explicit "remote" preference never confirms local.
        assert!(!is_host_confirmed_local_in(
            &mine,
            &pair,
            Some("remote"),
            &local
        ));

        // Unnamed host fails closed.
        let unnamed = host("host-x", None, None, None);
        assert!(!is_host_confirmed_local_in(
            &unnamed,
            std::slice::from_ref(&unnamed),
            None,
            &local
        ));

        // Generic/loopback names fail closed even if unique.
        let generic_local = LocalMachineIdentity::from_names(&["MacBook Pro", "localhost"]);
        let generic_host = host("host-g", Some("MacBook Pro"), None, None);
        assert!(!is_host_confirmed_local_in(
            &generic_host,
            std::slice::from_ref(&generic_host),
            None,
            &generic_local
        ));

        // Duplicate matching deviceNames fail closed (ambiguous).
        let dup_a = host("host-a", Some("Jun's Mac Studio"), None, None);
        let dup_b = host("host-b", Some("Jun's Mac Studio"), None, None);
        let dups = [dup_a.clone(), dup_b];
        assert!(!is_host_confirmed_local_in(&dup_a, &dups, None, &local));

        // Explicit isLocal flag is authoritative when unambiguous and non-contradictory.
        let flag_local = host("host-1", Some("other-label"), None, Some(true));
        let flag_remote = host("host-2", Some("juns-studio"), None, Some(false));
        assert!(is_host_confirmed_local_in(
            &flag_local,
            &[flag_local.clone(), flag_remote.clone()],
            None,
            &local
        ));
        assert!(!is_host_confirmed_local_in(
            &flag_remote,
            &[flag_local.clone(), flag_remote.clone()],
            None,
            &local
        ));

        // Multiple hosts claiming isLocal: true fail closed (ambiguous).
        let flag_local_2 = host("host-3", Some("another-label"), None, Some(true));
        assert!(!is_host_confirmed_local_in(
            &flag_local,
            &[flag_local.clone(), flag_local_2],
            None,
            &local
        ));

        // Contradictory isLocal: true with mismatched hostname fails closed.
        let conflicting = host(
            "host-c",
            Some("juns-studio"),
            Some("other-box.local"),
            Some(true),
        );
        assert!(!is_host_confirmed_local_in(
            &conflicting,
            std::slice::from_ref(&conflicting),
            None,
            &local
        ));

        // Mismatched hostname overrides a matching deviceName.
        let mismatch = host("host-m", Some("juns-studio"), Some("other-box.local"), None);
        assert!(!is_host_confirmed_local_in(
            &mismatch,
            std::slice::from_ref(&mismatch),
            None,
            &local
        ));

        // Malformed optional fields (non-bool isLocal, non-string hostname) do not break host list parsing.
        let parsed: Vec<RemoteHostInfo> = serde_json::from_value(json!([
            {
                "id": "host-1",
                "deviceName": "juns-studio",
                "hostname": 12345,
                "isLocal": "yes",
                "online": true,
                "remoteControlEnabled": true
            }
        ]))
        .expect("lenient deserialization preserves host entry");
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].hostname, None);
        assert_eq!(parsed[0].is_local, None);
    }
}
