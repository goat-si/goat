//! Local host attachment, Pen mesh control, and owner account connectivity (`goat2 connect`).
//!
//! Host credentials in `host.json` and invite/join tokens are never included in reports or errors.
//!
//! A host counts as attachable only when it is proven to be this data dir's host: `host.json` and
//! `/health` name the same non-empty instance, the same pid and the requested data dir (the
//! desktop's `hostAttach.ts` rule; an empty legacy instance proves nothing).

use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, SecondsFormat, Utc};
use goat2_contracts::{
    AccountAuthStatus, AccountIdentity, AccountProvider, AccountState, ConnectActionResult,
    ConnectInvite, ConnectInviteStatus, ConnectJoinResult, ConnectLoginStart, ConnectRelayMode,
    ConnectRevokeResult, ConnectStatus, EntitlementSnapshot, OwnerProfile,
};
use serde_json::{Value, json};
use url::Url;

use crate::cli::CliOutcome;
use crate::cli::client::scrub_text;

/// Default invite lifetime in seconds (10 minutes).
pub const DEFAULT_INVITE_TTL_SECS: u64 = 600;
/// Minimum allowed invite TTL in seconds (1 minute).
pub const MIN_INVITE_TTL_SECS: u64 = 60;
/// Maximum allowed invite TTL in seconds (24 hours).
pub const MAX_INVITE_TTL_SECS: u64 = 86_400;

/// Default public login portal URL when neither `--login-url` nor `GOAT2_LOGIN_URL` is set.
pub const DEFAULT_LOGIN_URL: &str = "https://accounts.goat.sh";

const PEN_CONTROL_TIMEOUT: Duration = Duration::from_secs(5);
const PEN_ANSWER_CAP: u64 = 256 * 1024;

/// Parsed `goat2 connect` subcommand.
#[derive(Clone, PartialEq, Eq)]
pub enum ConnectCommand {
    Status,
    Invite {
        ttl_secs: u64,
    },
    Join {
        token: String,
        name: Option<String>,
    },
    Login {
        provider: AccountProvider,
        login_url: Option<String>,
    },
    Logout {
        delete_account: bool,
    },
    Unbind,
    Leave {
        force: bool,
    },
    Revoke {
        target_id: String,
    },
}

impl fmt::Debug for ConnectCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Status => f.write_str("Status"),
            Self::Invite { ttl_secs } => f
                .debug_struct("Invite")
                .field("ttl_secs", ttl_secs)
                .finish(),
            Self::Join { name, .. } => f
                .debug_struct("Join")
                .field("token", &"<redacted>")
                .field("name", name)
                .finish(),
            Self::Login {
                provider,
                login_url,
            } => f
                .debug_struct("Login")
                .field("provider", provider)
                .field("login_url", login_url)
                .finish(),
            Self::Logout { delete_account } => f
                .debug_struct("Logout")
                .field("delete_account", delete_account)
                .finish(),
            Self::Unbind => f.write_str("Unbind"),
            Self::Leave { force } => f.debug_struct("Leave").field("force", force).finish(),
            Self::Revoke { target_id } => f
                .debug_struct("Revoke")
                .field("target_id", target_id)
                .finish(),
        }
    }
}

/// Errors returned by a [`PenControlTransport`] call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PenControlError {
    /// No running Pen daemon answered on the local control socket.
    NotRunning(String),
    /// The Pen daemon rejected the request with an error message.
    Refused(String),
    /// The Pen daemon reported that the op is unsupported (`unknown op`).
    UnsupportedOp(String),
    /// Transport timeout or malformed reply.
    Transport(String),
}

impl PenControlError {
    pub fn message(&self) -> &str {
        match self {
            Self::NotRunning(m)
            | Self::Refused(m)
            | Self::UnsupportedOp(m)
            | Self::Transport(m) => m,
        }
    }
}

/// Transport for single-line JSON request/response operations against the local Pen daemon.
#[async_trait]
pub trait PenControlTransport: Send + Sync {
    async fn call(&self, request: Value) -> Result<Value, PenControlError>;
}

/// Real local Pen control-socket transport (`<data_dir>/pen/control.sock`).
pub struct UnixPenControlTransport {
    data_dir: PathBuf,
}

impl UnixPenControlTransport {
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
        }
    }
}

#[async_trait]
impl PenControlTransport for UnixPenControlTransport {
    async fn call(&self, request: Value) -> Result<Value, PenControlError> {
        let node = crate::pen_service::pen_node(&self.data_dir);
        call_pen_socket(&node, request).await
    }
}

#[cfg(unix)]
async fn call_pen_socket(
    node: &goat2_mesh::pen::PenNode,
    request: Value,
) -> Result<Value, PenControlError> {
    use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};

    node.check_channel()
        .map_err(|e| PenControlError::NotRunning(e.to_string()))?;

    let sock_path = node.socket_path();
    let stream = tokio::time::timeout(
        PEN_CONTROL_TIMEOUT,
        tokio::net::UnixStream::connect(&sock_path),
    )
    .await
    .map_err(|_| PenControlError::Transport("timed out connecting to Pen control socket".into()))?
    .map_err(|err| match err.kind() {
        std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused => {
            PenControlError::NotRunning(format!(
                "no Pen node answers at {} (start it before running connect commands)",
                sock_path.display()
            ))
        }
        _ => PenControlError::Transport(format!("Pen control socket error: {err}")),
    })?;

    let mut payload = serde_json::to_vec(&request)
        .map_err(|err| PenControlError::Transport(format!("encode Pen request: {err}")))?;
    payload.push(b'\n');

    let (read_half, mut write_half) = tokio::io::split(stream);
    let mut reader = BufReader::new(read_half);

    let line = tokio::time::timeout(PEN_CONTROL_TIMEOUT, async {
        write_half
            .write_all(&payload)
            .await
            .map_err(|err| PenControlError::Transport(format!("write Pen request: {err}")))?;
        let mut buf = Vec::new();
        let n = (&mut reader)
            .take(PEN_ANSWER_CAP + 1)
            .read_until(b'\n', &mut buf)
            .await
            .map_err(|err| PenControlError::Transport(format!("read Pen reply: {err}")))?;
        if n == 0 {
            return Err(PenControlError::Transport(
                "Pen node closed the control socket before replying".into(),
            ));
        }
        if buf.last() != Some(&b'\n') {
            return Err(PenControlError::Transport(
                "Pen reply exceeded size cap or lacked newline".into(),
            ));
        }
        Ok(buf)
    })
    .await
    .map_err(|_| PenControlError::Transport("Pen node did not reply in time".into()))??;

    let value: Value = serde_json::from_slice(&line)
        .map_err(|_| PenControlError::Transport("Pen node replied with invalid JSON".into()))?;
    if let Some(err_msg) = value.get("error").and_then(Value::as_str) {
        if err_msg.to_ascii_lowercase().contains("unknown op") {
            return Err(PenControlError::UnsupportedOp(err_msg.to_owned()));
        }
        return Err(PenControlError::Refused(err_msg.to_owned()));
    }
    Ok(value)
}

#[cfg(not(unix))]
async fn call_pen_socket(
    node: &goat2_mesh::pen::PenNode,
    _request: Value,
) -> Result<Value, PenControlError> {
    node.check_channel()
        .map_err(|e| PenControlError::NotRunning(e.to_string()))?;
    Err(PenControlError::Transport(
        "Pen control socket is not supported on this platform yet".into(),
    ))
}

/// The verified host record for `data_dir`, or why it is not attachable.
fn verified(data_dir: &Path) -> Result<crate::server::HostJson, &'static str> {
    let record =
        crate::server::read_host_json(&data_dir.join("host.json")).ok_or("no host.json")?;
    if record.instance.is_empty() {
        return Err("host.json is from an older goat2-host (no instance)");
    }
    let wanted = std::fs::canonicalize(data_dir).map_err(|_| "data dir not found")?;
    let same_dir =
        |dir: &str| !dir.is_empty() && std::fs::canonicalize(dir).is_ok_and(|d| d == wanted);
    if !same_dir(&record.data_dir) {
        return Err("host.json names another data dir");
    }
    let health = crate::server::get_health(record.port).ok_or("not answering")?;
    let same_host = health["instance"].as_str() == Some(record.instance.as_str())
        && health["pid"].as_u64() == Some(u64::from(record.pid))
        && health["dataDir"].as_str().is_some_and(same_dir);
    if same_host {
        Ok(record)
    } else {
        Err("another server answers on the port")
    }
}

/// Legacy host attachment report used by `goat2-host connect`.
pub fn report(data_dir: &Path, json: bool) -> (String, bool) {
    let host = verified(data_dir);
    let running = host.is_ok();
    let ws_url = host
        .as_ref()
        .ok()
        .map(|h| format!("ws://127.0.0.1:{}/ws", h.port));
    let hint = if running {
        "The token is in host.json (0600, readable only by this user)."
    } else {
        "Start a host with goat2-host serve or goat2-host service install."
    };
    let result = serde_json::json!({
        "running": running,
        "pid": host.as_ref().ok().map(|h| h.pid),
        "owner": host.as_ref().ok().map(|h| h.owner),
        "version": host.as_ref().ok().map(|h| h.version.clone()),
        "wsUrl": ws_url,
        "dataDir": data_dir,
        "reason": host.as_ref().err().copied(),
        "hint": hint,
    });
    if json {
        (result.to_string(), running)
    } else if running {
        (
            format!(
                "Running: yes\nPID: {}\nOwner: {}\nVersion: {}\nWebSocket: {}\nData directory: {}\n{}",
                result["pid"],
                result["owner"].as_str().unwrap_or("unknown"),
                result["version"].as_str().unwrap_or("unknown"),
                result["wsUrl"].as_str().unwrap_or("unknown"),
                data_dir.display(),
                hint
            ),
            true,
        )
    } else {
        (
            format!(
                "Running: no\nData directory: {}\n{}",
                data_dir.display(),
                hint
            ),
            false,
        )
    }
}

/// Validates a `--login-url` override: must be `https://` or loopback `http://`, with no
/// embedded credentials or control characters.
pub fn validate_login_url(raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.chars().count() > 2048
        || trimmed
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '\u{2028}' | '\u{2029}'))
    {
        return Err("login URL must be a valid https:// (or loopback http://) URL");
    }
    let parsed = Url::parse(trimmed)
        .map_err(|_| "login URL must be a valid https:// (or loopback http://) URL")?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("login URL must not include embedded credentials");
    }
    match parsed.scheme() {
        "https" => {
            if parsed.host_str().is_none() {
                return Err("login URL must include a host");
            }
        }
        "http" => {
            let is_loopback = matches!(
                parsed.host(),
                Some(url::Host::Domain(h)) if h.eq_ignore_ascii_case("localhost")
            ) || matches!(
                parsed.host(),
                Some(url::Host::Ipv4(ip)) if ip.is_loopback()
            ) || matches!(
                parsed.host(),
                Some(url::Host::Ipv6(ip)) if ip.is_loopback()
            );
            if !is_loopback {
                return Err("non-loopback login URL must use https://");
            }
        }
        _ => return Err("login URL must use https:// (or http:// for loopback)"),
    }
    Ok(trimmed.trim_end_matches('/').to_owned())
}

/// Validates a target identifier for `goat2 connect revoke <target_id>`.
pub fn validate_target_id(raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    let b = trimmed.as_bytes();
    if !(1..=128).contains(&b.len())
        || !b[0].is_ascii_alphanumeric()
        || !b
            .iter()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-' | b':'))
    {
        return Err("target id must be 1..=128 ASCII identifier characters");
    }
    Ok(trimmed.to_owned())
}

/// Validates an invite/join token or `goat2://connect/join?token=...` URI without echoing it.
pub fn validate_join_token(raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 2048
        || !trimmed.bytes().all(|b| (33..=126).contains(&b))
    {
        return Err("join token must be non-empty printable ASCII without spaces");
    }
    if trimmed.starts_with("goat2://")
        && let Ok(parsed) = Url::parse(trimmed)
        && let Some((_, token)) = parsed
            .query_pairs()
            .find(|(k, _)| k == "code" || k == "token")
    {
        let extracted = token.trim();
        if extracted.is_empty()
            || extracted.len() > 2048
            || !extracted.bytes().all(|b| (33..=126).contains(&b))
        {
            return Err("join URI does not contain a valid token");
        }
        return Ok(extracted.to_owned());
    }
    Ok(trimmed.to_owned())
}

/// Executes one `goat2 connect` subcommand using the real local Pen control socket.
pub async fn execute(data_dir: &Path, command: &ConnectCommand) -> CliOutcome {
    let transport = UnixPenControlTransport::new(data_dir);
    execute_with_transport(data_dir, command, &transport).await
}

/// Executes one `goat2 connect` subcommand against an injectable [`PenControlTransport`].
pub async fn execute_with_transport(
    data_dir: &Path,
    command: &ConnectCommand,
    transport: &dyn PenControlTransport,
) -> CliOutcome {
    match command {
        ConnectCommand::Status => execute_status(data_dir, transport).await,
        ConnectCommand::Invite { ttl_secs } => execute_invite(*ttl_secs, transport).await,
        ConnectCommand::Join { token, name } => {
            execute_join(token, name.as_deref(), transport).await
        }
        ConnectCommand::Login {
            provider,
            login_url,
        } => execute_login(data_dir, *provider, login_url.as_deref(), transport).await,
        ConnectCommand::Logout { delete_account } => {
            execute_logout(data_dir, *delete_account, transport).await
        }
        ConnectCommand::Unbind => execute_unbind(data_dir, transport).await,
        ConnectCommand::Leave { force } => execute_leave(data_dir, *force, transport).await,
        ConnectCommand::Revoke { target_id } => {
            execute_revoke(data_dir, target_id, transport).await
        }
    }
}

fn account_state_path(data_dir: &Path) -> PathBuf {
    data_dir.join("account").join("state.json")
}

/// Loads persisted non-secret local account state, falling back to anonymous mode.
pub fn load_local_account_state(data_dir: &Path) -> AccountState {
    let path = account_state_path(data_dir);
    let Ok(bytes) = std::fs::read(&path) else {
        return AccountState::anonymous();
    };
    serde_json::from_slice(&bytes).unwrap_or_else(|_| AccountState::anonymous())
}

/// Persists non-secret local account state atomically with owner-only permissions on Unix.
pub fn save_local_account_state(data_dir: &Path, state: &AccountState) -> Result<(), String> {
    let path = account_state_path(data_dir);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("create account state dir: {e}"))?;
    }
    let bytes =
        serde_json::to_vec_pretty(state).map_err(|e| format!("serialize account state: {e}"))?;
    let tmp = path.with_extension(format!("json.tmp.{}", uuid::Uuid::new_v4().simple()));
    std::fs::write(&tmp, &bytes).map_err(|e| format!("write account state: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("restrict account state permissions: {e}"))?;
    }
    std::fs::rename(&tmp, &path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("commit account state: {e}")
    })
}

/// Removes persisted local account state if present.
pub fn clear_local_account_state(data_dir: &Path) -> Result<(), String> {
    let path = account_state_path(data_dir);
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(format!("remove local account state: {err}")),
    }
}

fn count_paired_devices(data_dir: &Path) -> u32 {
    let path = data_dir.join("mesh").join("phones.json");
    let Ok(bytes) = std::fs::read(&path) else {
        return 0;
    };
    let Ok(val) = serde_json::from_slice::<Value>(&bytes) else {
        return 0;
    };
    val.get("phones")
        .and_then(Value::as_array)
        .map(|arr| u32::try_from(arr.len()).unwrap_or(u32::MAX))
        .unwrap_or(0)
}

fn millis_to_rfc3339(ms: i64) -> Option<String> {
    DateTime::<Utc>::from_timestamp_millis(ms)
        .map(|dt| dt.to_rfc3339_opts(SecondsFormat::Secs, true))
}

fn parse_account_from_pen(
    pen_val: &Value,
    mesh_id: Option<&str>,
    fallback: &AccountState,
) -> AccountState {
    if let Some(acct_val) = pen_val.get("accountState")
        && let Ok(parsed) = serde_json::from_value::<AccountState>(acct_val.clone())
    {
        return parsed;
    }

    if let Some(acct) = pen_val.get("account")
        && !acct.is_null()
    {
        // Either already an AccountState or Pen's mesh.Account (`sub`, `email`, `loginUrl`, `provider`, `accountId`).
        if let Ok(parsed) = serde_json::from_value::<AccountState>(acct.clone()) {
            return parsed;
        }
        let sub = acct
            .get("sub")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty());
        let email = acct
            .get("email")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let login_url = acct
            .get("loginUrl")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let account_id = acct
            .get("accountId")
            .and_then(Value::as_str)
            .or(sub)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let provider = acct
            .get("provider")
            .and_then(Value::as_str)
            .and_then(|p| p.parse::<AccountProvider>().ok())
            .unwrap_or(AccountProvider::Google);
        let display_name = acct
            .get("displayName")
            .and_then(Value::as_str)
            .or(email.as_deref())
            .or(account_id.as_deref())
            .unwrap_or("Account Owner")
            .to_owned();
        let bound_at = acct
            .get("boundAt")
            .and_then(|v| {
                v.as_str()
                    .map(str::to_owned)
                    .or_else(|| v.as_i64().and_then(millis_to_rfc3339))
            })
            .or_else(|| fallback.bound_at.clone());
        let entitlement = pen_val
            .get("entitlement")
            .and_then(|v| serde_json::from_value::<EntitlementSnapshot>(v.clone()).ok())
            .or_else(|| fallback.entitlement.clone());
        let profile = account_id.as_ref().map(|aid| OwnerProfile {
            account_id: aid.clone(),
            display_name: display_name.clone(),
            email: email.clone(),
            avatar_url: None,
            identities: sub
                .map(|s| {
                    vec![AccountIdentity {
                        provider,
                        provider_sub: s.to_owned(),
                        email: email.clone(),
                        display_name: Some(display_name.clone()),
                        verified: true,
                        linked_at: bound_at.clone(),
                    }]
                })
                .unwrap_or_default(),
            created_at: None,
            updated_at: None,
        });
        return AccountState {
            status: AccountAuthStatus::SignedIn,
            account_id,
            profile,
            mesh_id: mesh_id
                .map(str::to_owned)
                .or_else(|| fallback.mesh_id.clone()),
            login_url: login_url.or_else(|| fallback.login_url.clone()),
            bound_at,
            entitlement,
            anonymous_mode: false,
        };
    }

    let mut state = fallback.clone();
    if state.mesh_id.is_none()
        && let Some(mid) = mesh_id
        && !mid.is_empty()
    {
        state.mesh_id = Some(mid.to_owned());
    }
    if let Some(ent) = pen_val
        .get("entitlement")
        .and_then(|v| serde_json::from_value::<EntitlementSnapshot>(v.clone()).ok())
    {
        state.entitlement = Some(ent);
    }
    state
}

fn determine_relay_mode(pen_reply: Option<&Value>, account: &AccountState) -> ConnectRelayMode {
    let Some(pen) = pen_reply else {
        return ConnectRelayMode::Offline;
    };
    if let Some(explicit) = pen
        .get("relayMode")
        .and_then(|v| serde_json::from_value::<ConnectRelayMode>(v.clone()).ok())
    {
        return explicit;
    }
    if account.anonymous_mode || account.status == AccountAuthStatus::Anonymous {
        return ConnectRelayMode::DisabledAnonymous;
    }
    if account
        .entitlement
        .as_ref()
        .is_some_and(|e| !e.relay_allowed)
    {
        return ConnectRelayMode::DirectOnly;
    }
    let has_relay = pen
        .get("relay")
        .and_then(Value::as_str)
        .is_some_and(|r| !r.is_empty());
    let uplink_up = pen
        .get("uplink")
        .and_then(Value::as_str)
        .is_some_and(|u| u.eq_ignore_ascii_case("up") || u.eq_ignore_ascii_case("connected"));
    if has_relay && uplink_up {
        ConnectRelayMode::DirectAndRelay
    } else {
        ConnectRelayMode::DirectOnly
    }
}

fn non_empty_id(val: Option<&str>) -> Option<String> {
    val.map(str::trim)
        .filter(|s| !s.is_empty() && validate_target_id(s).is_ok())
        .map(str::to_owned)
}

async fn execute_status(data_dir: &Path, transport: &dyn PenControlTransport) -> CliOutcome {
    let data_dir_owned = data_dir.to_path_buf();
    let host = tokio::task::spawn_blocking(move || verified(&data_dir_owned))
        .await
        .unwrap_or(Err("host check failed"));
    let host_running = host.is_ok();
    let (pid, owner, version, ws_url, reason, host_secrets) = match &host {
        Ok(h) => {
            let mut secrets = Vec::new();
            if let Some(tok) = &h.token
                && !tok.is_empty()
            {
                secrets.push(tok.clone());
            }
            let owner_str = serde_json::to_value(h.owner)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned));
            let ver = (!h.version.trim().is_empty()).then(|| h.version.trim().to_owned());
            (
                Some(h.pid),
                owner_str,
                ver,
                Some(format!("ws://127.0.0.1:{}/ws", h.port)),
                None,
                secrets,
            )
        }
        Err(why) => (None, None, None, None, Some((*why).to_owned()), Vec::new()),
    };

    let hint = if host_running {
        "The token is in host.json (0600, readable only by this user)."
    } else {
        "Start a host with goat2-host serve or goat2-host service install."
    };

    let local_account = load_local_account_state(data_dir);
    let pen_reply = match transport.call(json!({ "op": "ls" })).await {
        Ok(v) => Some(v),
        Err(PenControlError::UnsupportedOp(_)) => {
            transport.call(json!({ "op": "status" })).await.ok()
        }
        Err(_) => None,
    };

    let pen_node_id = pen_reply.as_ref().and_then(|v| {
        non_empty_id(
            v.get("self")
                .and_then(Value::as_str)
                .or_else(|| v.get("nodeId").and_then(Value::as_str)),
        )
    });
    let mesh_id = pen_reply
        .as_ref()
        .and_then(|v| non_empty_id(v.get("meshId").and_then(Value::as_str)));

    let linked_machines = pen_reply
        .as_ref()
        .map(|v| {
            if let Some(members) = v.get("members").and_then(Value::as_array) {
                let peers = members
                    .iter()
                    .filter(|m| m.get("self").and_then(Value::as_bool) != Some(true))
                    .count();
                u32::try_from(peers).unwrap_or(u32::MAX)
            } else if let Some(count) = v.get("members").and_then(Value::as_u64) {
                u32::try_from(count.saturating_sub(1)).unwrap_or(u32::MAX)
            } else {
                0
            }
        })
        .unwrap_or(0);

    let paired_devices = pen_reply
        .as_ref()
        .and_then(|v| v.get("pairedDevices").and_then(Value::as_u64))
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or_else(|| count_paired_devices(data_dir));

    let account = match &pen_reply {
        Some(pen) => parse_account_from_pen(pen, mesh_id.as_deref(), &local_account),
        None => local_account,
    };
    let relay_mode = determine_relay_mode(pen_reply.as_ref(), &account);

    let status = ConnectStatus {
        host_running,
        pid,
        owner,
        version,
        ws_url,
        data_dir: data_dir.display().to_string(),
        reason,
        hint: hint.to_owned(),
        pen_node_id,
        mesh_id: mesh_id.or_else(|| account.mesh_id.clone()),
        relay_mode,
        linked_machines,
        paired_devices,
        account,
    };

    match serde_json::to_value(&status) {
        Ok(mut val) => {
            crate::control::redact_value(&mut val, &host_secrets);
            CliOutcome::Applied(val)
        }
        Err(err) => CliOutcome::error(
            "serialization_error",
            scrub_text(
                &format!("failed to encode connect status: {err}"),
                &host_secrets,
            ),
        ),
    }
}

async fn execute_invite(ttl_secs: u64, transport: &dyn PenControlTransport) -> CliOutcome {
    if !(MIN_INVITE_TTL_SECS..=MAX_INVITE_TTL_SECS).contains(&ttl_secs) {
        return CliOutcome::error(
            "invalid_arguments",
            format!(
                "--ttl must be between {MIN_INVITE_TTL_SECS} and {MAX_INVITE_TTL_SECS} seconds"
            ),
        );
    }

    let ttl_ms = ttl_secs.saturating_mul(1000);
    let reply = match transport
        .call(json!({ "op": "invite", "ttlMs": ttl_ms }))
        .await
    {
        Ok(val) => val,
        Err(err) => return map_pen_error(err, &[]),
    };

    let Some(code) = reply
        .get("token")
        .or_else(|| reply.get("code"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 2048 && s.bytes().all(|b| (33..=126).contains(&b)))
    else {
        return CliOutcome::error(
            "protocol_error",
            "Pen node returned an invite without a valid code",
        );
    };

    let now = Utc::now();
    let created_at = now.to_rfc3339_opts(SecondsFormat::Secs, true);
    let expires_at = reply
        .get("expiresAt")
        .and_then(|v| {
            v.as_str()
                .filter(|s| goat2_contracts::serde_util::is_rfc3339(s))
                .map(str::to_owned)
                .or_else(|| v.as_i64().and_then(millis_to_rfc3339))
        })
        .unwrap_or_else(|| {
            (now + chrono::Duration::seconds(ttl_secs as i64))
                .to_rfc3339_opts(SecondsFormat::Secs, true)
        });

    let invite_id = reply
        .get("id")
        .or_else(|| reply.get("inviteId"))
        .and_then(Value::as_str)
        .and_then(|s| validate_target_id(s).ok())
        .unwrap_or_else(|| format!("inv-{}", &uuid::Uuid::new_v4().simple().to_string()[..16]));

    let uri = reply
        .get("uri")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && s.len() <= 2048 && s.bytes().all(|b| (33..=126).contains(&b)))
        .map(str::to_owned)
        .or_else(|| {
            let candidate = format!("goat2://connect/join?code={code}");
            (candidate.len() <= 2048).then_some(candidate)
        });

    let invite = ConnectInvite {
        invite_id,
        mesh_id: non_empty_id(reply.get("meshId").and_then(Value::as_str)),
        node_id: non_empty_id(reply.get("nodeId").and_then(Value::as_str)),
        code: code.to_owned(),
        uri,
        created_at,
        expires_at,
        single_use: reply
            .get("singleUse")
            .and_then(Value::as_bool)
            .unwrap_or(true),
        status: ConnectInviteStatus::Active,
    };

    match serde_json::to_value(&invite) {
        Ok(val) => CliOutcome::Applied(val),
        Err(err) => CliOutcome::error(
            "serialization_error",
            scrub_text(
                &format!("failed to encode invite: {err}"),
                &[code.to_owned()],
            ),
        ),
    }
}

async fn execute_join(
    raw_token: &str,
    name: Option<&str>,
    transport: &dyn PenControlTransport,
) -> CliOutcome {
    let secrets = vec![raw_token.to_owned()];
    let token = match validate_join_token(raw_token) {
        Ok(t) => t,
        Err(msg) => return CliOutcome::error("invalid_join_token", msg),
    };
    let mut secrets = secrets;
    if token != raw_token {
        secrets.push(token.clone());
    }

    let clean_name = match name {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty()
                || trimmed.encode_utf16().count() > 256
                || trimmed.chars().any(char::is_control)
                || trimmed.contains(['\u{2028}', '\u{2029}'])
            {
                return CliOutcome::error(
                    "invalid_arguments",
                    "machine name must be non-empty printable text (at most 256 UTF-16 units)",
                );
            }
            Some(trimmed.to_owned())
        }
        None => None,
    };

    let mut req = json!({
        "op": "join",
        "token": token,
    });
    if let Some(ref n) = clean_name {
        req["name"] = Value::String(n.clone());
    }

    let reply = match transport.call(req).await {
        Ok(val) => val,
        Err(err) => return map_pen_error(err, &secrets),
    };

    let member_count = reply
        .get("members")
        .and_then(|m| m.as_array().map(|a| a.len() as u64).or_else(|| m.as_u64()))
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or(1);

    let result = ConnectJoinResult {
        joined: true,
        mesh_id: non_empty_id(reply.get("meshId").and_then(Value::as_str)),
        node_id: non_empty_id(
            reply
                .get("self")
                .and_then(Value::as_str)
                .or_else(|| reply.get("nodeId").and_then(Value::as_str)),
        ),
        name: clean_name.or_else(|| {
            reply
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        }),
        member_count,
    };

    match serde_json::to_value(&result) {
        Ok(mut val) => {
            crate::control::redact_value(&mut val, &secrets);
            CliOutcome::Applied(val)
        }
        Err(err) => CliOutcome::error(
            "serialization_error",
            scrub_text(&format!("failed to encode join result: {err}"), &secrets),
        ),
    }
}

async fn execute_login(
    data_dir: &Path,
    provider: AccountProvider,
    login_url_override: Option<&str>,
    transport: &dyn PenControlTransport,
) -> CliOutcome {
    let default_url = std::env::var("GOAT2_LOGIN_URL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_LOGIN_URL.to_owned());
    let login_url = match validate_login_url(login_url_override.unwrap_or(&default_url)) {
        Ok(url) => url,
        Err(msg) => return CliOutcome::error("invalid_login_url", msg),
    };

    let local_account = load_local_account_state(data_dir);
    let reply = transport
        .call(json!({
            "op": "account.login",
            "provider": provider.as_str(),
            "loginUrl": login_url,
        }))
        .await;

    let start = match reply {
        Ok(val) => {
            let mesh_id = non_empty_id(val.get("meshId").and_then(Value::as_str));
            let mut account = parse_account_from_pen(&val, mesh_id.as_deref(), &local_account);
            if account.login_url.is_none() {
                account.login_url = Some(login_url.clone());
            }
            if account.status == AccountAuthStatus::SignedIn {
                let _ = save_local_account_state(data_dir, &account);
            }
            let verification_uri = val
                .get("verificationUri")
                .and_then(Value::as_str)
                .and_then(|u| validate_login_url(u).ok());
            let user_code = val
                .get("userCode")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty() && s.chars().count() <= 64)
                .map(str::to_owned);
            let expires_at = val.get("expiresAt").and_then(|v| {
                v.as_str()
                    .filter(|s| goat2_contracts::serde_util::is_rfc3339(s))
                    .map(str::to_owned)
                    .or_else(|| v.as_i64().and_then(millis_to_rfc3339))
            });
            ConnectLoginStart {
                provider,
                login_url,
                verification_uri,
                user_code,
                expires_at,
                account,
            }
        }
        Err(PenControlError::UnsupportedOp(_)) => {
            // Pen daemon is running an older control surface without `account.login`:
            // provide a clean browser login URI for the selected provider.
            let verification_uri = format!("{login_url}/auth/{}", provider.as_str());
            let expires_at = (Utc::now() + chrono::Duration::minutes(15))
                .to_rfc3339_opts(SecondsFormat::Secs, true);
            ConnectLoginStart {
                provider,
                login_url,
                verification_uri: Some(verification_uri),
                user_code: None,
                expires_at: Some(expires_at),
                account: local_account,
            }
        }
        Err(err) => return map_pen_error(err, &[]),
    };

    match serde_json::to_value(&start) {
        Ok(mut val) => {
            crate::control::redact_value(&mut val, &[]);
            CliOutcome::Applied(val)
        }
        Err(err) => CliOutcome::error(
            "serialization_error",
            scrub_text(&format!("failed to encode login response: {err}"), &[]),
        ),
    }
}

async fn execute_logout(
    data_dir: &Path,
    delete_account: bool,
    transport: &dyn PenControlTransport,
) -> CliOutcome {
    if delete_account {
        match transport.call(json!({ "op": "account.delete" })).await {
            Ok(val) => {
                if val.get("needsApproval").and_then(Value::as_bool) == Some(true)
                    || val.get("status").and_then(Value::as_str) == Some("needs_approval")
                {
                    let handoff_id = val
                        .get("handoffId")
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                    let message = val
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("Confirm account deletion in GOAT before removing your account.")
                        .to_owned();
                    let mut details = val.get("details").cloned().unwrap_or_else(|| {
                        json!({
                            "action": "account.delete",
                            "irreversible": true,
                        })
                    });
                    crate::control::redact_value(&mut details, &[]);
                    return CliOutcome::NeedsApproval {
                        handoff_id,
                        message: scrub_text(&message, &[]),
                        details: Some(details),
                    };
                }

                if let Err(err) = clear_local_account_state(data_dir) {
                    return CliOutcome::error("storage_error", scrub_text(&err, &[]));
                }
                let deleting_state = AccountState {
                    status: if val.get("deleted").and_then(Value::as_bool) == Some(true) {
                        AccountAuthStatus::Anonymous
                    } else {
                        AccountAuthStatus::Deleting
                    },
                    ..AccountState::anonymous()
                };
                let result = ConnectActionResult {
                    action: "delete-account".to_owned(),
                    ok: true,
                    message: val
                        .get("message")
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or("Account deletion requested and local session cleared.")
                        .trim()
                        .to_owned(),
                    mesh_id: None,
                    target_id: None,
                    account: Some(deleting_state),
                };
                return serialize_outcome(&result);
            }
            Err(PenControlError::UnsupportedOp(_)) => {
                return CliOutcome::NeedsApproval {
                    handoff_id: None,
                    message: "Account deletion requires explicit confirmation in the GOAT account portal or desktop settings.".to_owned(),
                    details: Some(json!({
                        "action": "account.delete",
                        "reason": "unsupported_daemon_op",
                    })),
                };
            }
            Err(PenControlError::Refused(msg))
                if msg.contains("approval_required") || msg.contains("needs_human") =>
            {
                return CliOutcome::NeedsApproval {
                    handoff_id: None,
                    message: scrub_text(&msg, &[]),
                    details: Some(json!({ "action": "account.delete" })),
                };
            }
            Err(err) => return map_pen_error(err, &[]),
        }
    }

    // Standard local logout: clear persisted session and notify Pen best-effort.
    if let Err(err) = clear_local_account_state(data_dir) {
        return CliOutcome::error("storage_error", scrub_text(&err, &[]));
    }
    let _ = transport.call(json!({ "op": "account.logout" })).await;

    let result = ConnectActionResult {
        action: "logout".to_owned(),
        ok: true,
        message: "Signed out locally; switched to anonymous direct-only mode.".to_owned(),
        mesh_id: None,
        target_id: None,
        account: Some(AccountState::anonymous()),
    };
    serialize_outcome(&result)
}

async fn execute_unbind(data_dir: &Path, transport: &dyn PenControlTransport) -> CliOutcome {
    let reply = match transport.call(json!({ "op": "account-unbind" })).await {
        Ok(val) => val,
        Err(err) => return map_pen_error(err, &[]),
    };

    let mesh_id = non_empty_id(
        reply
            .get("status")
            .and_then(|s| s.get("meshId"))
            .and_then(Value::as_str)
            .or_else(|| reply.get("meshId").and_then(Value::as_str)),
    );

    let mut local = load_local_account_state(data_dir);
    if local.mesh_id.is_some() || local.bound_at.is_some() {
        local.mesh_id = None;
        local.bound_at = None;
        let _ = save_local_account_state(data_dir, &local);
    }

    let result = ConnectActionResult {
        action: "unbind".to_owned(),
        ok: true,
        message: "Mesh unbound from linked account.".to_owned(),
        mesh_id,
        target_id: None,
        account: Some(local),
    };
    serialize_outcome(&result)
}

async fn execute_leave(
    data_dir: &Path,
    force: bool,
    transport: &dyn PenControlTransport,
) -> CliOutcome {
    let mut mesh_id: Option<String> = None;
    if !force && let Ok(ls) = transport.call(json!({ "op": "ls" })).await {
        mesh_id = non_empty_id(ls.get("meshId").and_then(Value::as_str));
        let member_count = ls
            .get("members")
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or(0);
        let bound = ls.get("account").is_some_and(|a| !a.is_null());
        if member_count > 1 || bound {
            return CliOutcome::NeedsApproval {
                handoff_id: None,
                message: "Leaving this mesh revokes this machine's node key; re-run with --force to confirm.".to_owned(),
                details: Some(json!({
                    "action": "connect.leave",
                    "meshId": mesh_id,
                    "memberCount": member_count,
                    "accountBound": bound,
                    "confirmFlag": "--force",
                })),
            };
        }
    }

    let reply = match transport.call(json!({ "op": "leave" })).await {
        Ok(val) => val,
        Err(err) => return map_pen_error(err, &[]),
    };
    if mesh_id.is_none() {
        mesh_id = non_empty_id(reply.get("meshId").and_then(Value::as_str));
    }

    let mut local = load_local_account_state(data_dir);
    if local.mesh_id.is_some() || local.bound_at.is_some() {
        local.mesh_id = None;
        local.bound_at = None;
        let _ = save_local_account_state(data_dir, &local);
    }

    let result = ConnectActionResult {
        action: "leave".to_owned(),
        ok: true,
        message: "Left mesh and removed local node membership.".to_owned(),
        mesh_id,
        target_id: None,
        account: Some(local),
    };
    serialize_outcome(&result)
}

async fn execute_revoke(
    data_dir: &Path,
    raw_target: &str,
    transport: &dyn PenControlTransport,
) -> CliOutcome {
    let target_id = match validate_target_id(raw_target) {
        Ok(id) => id,
        Err(msg) => return CliOutcome::error("invalid_target_id", msg),
    };

    // Resolve nodeId -> signPub when Pen's `ls` lists the target as a mesh member.
    let mut subject = target_id.clone();
    let mut target_kind = "member".to_owned();
    if let Ok(ls) = transport.call(json!({ "op": "ls" })).await
        && let Some(members) = ls.get("members").and_then(Value::as_array)
    {
        for member in members {
            let node_id = member.get("nodeId").and_then(Value::as_str);
            let sign_pub = member.get("signPub").and_then(Value::as_str);
            let is_self = member.get("self").and_then(Value::as_bool) == Some(true);
            if node_id == Some(target_id.as_str()) || sign_pub == Some(target_id.as_str()) {
                if is_self {
                    return CliOutcome::error(
                        "cannot_revoke_self",
                        "cannot revoke this machine's own node; use `goat2 connect leave` instead",
                    );
                }
                if let Some(sp) = sign_pub.filter(|s| !s.is_empty()) {
                    subject = sp.to_owned();
                }
                break;
            }
        }
    }

    // Check if the target matches a paired phone in `<data_dir>/mesh/phones.json`.
    let phones_path = data_dir.join("mesh").join("phones.json");
    if let Ok(bytes) = std::fs::read(&phones_path)
        && let Ok(val) = serde_json::from_slice::<Value>(&bytes)
        && val
            .get("phones")
            .and_then(Value::as_array)
            .is_some_and(|arr| {
                arr.iter()
                    .any(|p| p.get("id").and_then(Value::as_str) == Some(target_id.as_str()))
            })
    {
        target_kind = "device".to_owned();
    }

    let reply = match transport
        .call(json!({ "op": "revoke", "subject": subject }))
        .await
    {
        Ok(val) => val,
        Err(err) => return map_pen_error(err, &[]),
    };

    let message = reply
        .get("message")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("Revoked {target_kind} {target_id}."));

    let result = ConnectRevokeResult {
        target_id,
        revoked: true,
        target_kind,
        message,
    };
    serialize_outcome(&result)
}

fn serialize_outcome<T: serde::Serialize>(value: &T) -> CliOutcome {
    match serde_json::to_value(value) {
        Ok(mut val) => {
            crate::control::redact_value(&mut val, &[]);
            CliOutcome::Applied(val)
        }
        Err(err) => CliOutcome::error(
            "serialization_error",
            scrub_text(&format!("failed to encode connect result: {err}"), &[]),
        ),
    }
}

fn map_pen_error(err: PenControlError, secrets: &[String]) -> CliOutcome {
    match err {
        PenControlError::NotRunning(msg) => {
            CliOutcome::error("pen_not_running", scrub_text(&msg, secrets))
        }
        PenControlError::Refused(msg) => {
            CliOutcome::error("pen_refused", scrub_text(&msg, secrets))
        }
        PenControlError::UnsupportedOp(msg) => {
            CliOutcome::error("unsupported_operation", scrub_text(&msg, secrets))
        }
        PenControlError::Transport(msg) => {
            CliOutcome::error("pen_transport_error", scrub_text(&msg, secrets))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::sync::{Arc, Mutex};

    use goat2_contracts::EntitlementTier;

    use super::*;

    /// A fake host for `dir`: host.json written, and one thread answering one /health request with
    /// `health`. It is blocked in accept() before this returns (AGENTS.md: a fake proves it is up
    /// before the deadline under test runs; the host's /health deadline is 2 s).
    struct FakeHost {
        handle: std::thread::JoinHandle<()>,
        port: u16,
    }

    impl FakeHost {
        /// Releases an accept() that no request reached (a report that refused before asking),
        /// then waits for the thread.
        fn finish(self) {
            let _ = std::net::TcpStream::connect(("127.0.0.1", self.port));
            self.handle.join().unwrap();
        }
    }

    fn fake_host(
        dir: &std::path::Path,
        instance: &str,
        record_dir: &str,
        health: impl FnOnce(u16) -> String + Send + 'static,
    ) -> FakeHost {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let record = crate::server::HostJson {
            pid: 123,
            port,
            instance: instance.into(),
            version: "test-version".into(),
            token: Some("secret-test-token".into()),
            data_dir: record_dir.into(),
            ..Default::default()
        };
        std::fs::write(dir.join("host.json"), serde_json::to_vec(&record).unwrap()).unwrap();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let handle = std::thread::spawn(move || {
            ready_tx.send(()).unwrap();
            let Ok((mut conn, _)) = listener.accept() else {
                return;
            };
            let mut request = [0; 1024];
            // The release connection from finish() sends nothing: no answer for it.
            if !matches!(conn.read(&mut request), Ok(n) if n > 0) {
                return;
            }
            let body = health(port);
            let _ = write!(
                conn,
                "HTTP/1.0 200 OK\r\nContent-Length: {}\r\n\r\n{}",
                body.len(),
                body
            );
        });
        ready_rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("fake host thread started");
        FakeHost { handle, port }
    }

    fn dir_str(dir: &std::path::Path) -> String {
        std::fs::canonicalize(dir).unwrap().display().to_string()
    }

    #[test]
    fn connect_missing_host_has_start_hint() {
        let dir = tempfile::tempdir().unwrap();
        let (output, running) = super::report(dir.path(), false);
        assert!(!running);
        assert!(output.contains("goat2-host serve"));
        assert!(output.contains("goat2-host service install"));
    }

    #[test]
    fn connect_live_host_has_url_but_no_token() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir_str(dir.path());
        let d2 = d.clone();
        let server = fake_host(dir.path(), "test-instance", &d, move |_| {
            serde_json::json!({"pid":123,"instance":"test-instance","dataDir":d2}).to_string()
        });
        let (output, running) = super::report(dir.path(), true);
        server.finish();
        assert!(running, "{output}");
        assert!(output.contains("ws://127.0.0.1:"));
        assert!(!output.contains("secret-test-token"));
        let (text, _) = super::report(dir.path(), false);
        assert!(!text.contains("secret-test-token"));
    }

    #[test]
    fn connect_refuses_health_without_or_with_another_data_dir() {
        for health_dir in [None, Some("/somewhere/else")] {
            let dir = tempfile::tempdir().unwrap();
            let d = dir_str(dir.path());
            let server = fake_host(dir.path(), "test-instance", &d, move |_| match health_dir {
                None => r#"{"pid":123,"instance":"test-instance"}"#.to_string(),
                Some(other) => {
                    serde_json::json!({"pid":123,"instance":"test-instance","dataDir":other})
                        .to_string()
                }
            });
            let (output, running) = super::report(dir.path(), true);
            server.finish();
            assert!(!running, "{output}");
            assert!(!output.contains("ws://"), "{output}");
        }
    }

    #[test]
    fn connect_refuses_a_record_for_another_data_dir() {
        let dir = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let o = dir_str(other.path());
        let o2 = o.clone();
        let server = fake_host(dir.path(), "test-instance", &o, move |_| {
            serde_json::json!({"pid":123,"instance":"test-instance","dataDir":o2}).to_string()
        });
        let (output, running) = super::report(dir.path(), true);
        server.finish();
        assert!(!running, "{output}");
        assert!(output.contains("another data dir"), "{output}");
    }

    #[test]
    fn connect_refuses_an_empty_legacy_instance() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir_str(dir.path());
        let d2 = d.clone();
        let server = fake_host(dir.path(), "", &d, move |_| {
            serde_json::json!({"pid":123,"instance":"","dataDir":d2}).to_string()
        });
        let (output, running) = super::report(dir.path(), true);
        server.finish();
        assert!(!running, "{output}");
        assert!(output.contains("older goat2-host"), "{output}");
    }

    type PenHandler = Box<dyn Fn(&Value) -> Result<Value, PenControlError> + Send + Sync>;

    /// Mock Pen control transport for deterministic connect unit tests.
    struct MockPen {
        seen: Arc<Mutex<Vec<Value>>>,
        handler: PenHandler,
    }

    impl MockPen {
        fn new(
            handler: impl Fn(&Value) -> Result<Value, PenControlError> + Send + Sync + 'static,
        ) -> (Self, Arc<Mutex<Vec<Value>>>) {
            let seen = Arc::new(Mutex::new(Vec::new()));
            (
                Self {
                    seen: seen.clone(),
                    handler: Box::new(handler),
                },
                seen,
            )
        }
    }

    #[async_trait]
    impl PenControlTransport for MockPen {
        async fn call(&self, request: Value) -> Result<Value, PenControlError> {
            self.seen.lock().unwrap().push(request.clone());
            (self.handler)(&request)
        }
    }

    #[tokio::test]
    async fn status_combines_verified_host_pen_mesh_phones_and_account_without_token() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir_str(dir.path());
        let d2 = d.clone();
        std::fs::create_dir_all(dir.path().join("mesh")).unwrap();
        std::fs::write(
            dir.path().join("mesh/phones.json"),
            serde_json::to_vec(&json!({
                "phones": [
                    {"id": "aaaaaaaaaaaaaaaaaaaaaaaaaa", "name": "iPhone"}
                ]
            }))
            .unwrap(),
        )
        .unwrap();

        let server = fake_host(dir.path(), "inst-status", &d, move |_| {
            json!({"pid": 123, "instance": "inst-status", "dataDir": d2}).to_string()
        });

        let (pen, _) = MockPen::new(|req| {
            assert_eq!(req["op"], "ls");
            Ok(json!({
                "self": "aaaaaaaaaaaaaaaaaaaaaaaaaa",
                "meshId": "mmmmmmmmmmmmmmmmmmmmmmmmmm",
                "relay": "https://relay.example.com",
                "uplink": "up",
                "members": [
                    {"nodeId": "aaaaaaaaaaaaaaaaaaaaaaaaaa", "self": true},
                    {"nodeId": "bbbbbbbbbbbbbbbbbbbbbbbbbb", "self": false},
                    {"nodeId": "cccccccccccccccccccccccccc", "self": false}
                ],
                "account": {
                    "accountId": "acct-42",
                    "sub": "google-sub-42",
                    "email": "owner@example.com",
                    "provider": "google",
                    "loginUrl": "https://accounts.example.com"
                }
            }))
        });

        let outcome = execute_with_transport(dir.path(), &ConnectCommand::Status, &pen).await;
        server.finish();

        let CliOutcome::Applied(val) = outcome else {
            panic!("expected Applied, got {outcome:?}");
        };
        assert!(!val.to_string().contains("secret-test-token"));
        let status: ConnectStatus = serde_json::from_value(val).unwrap();
        assert!(status.host_running);
        assert_eq!(status.pid, Some(123));
        assert_eq!(
            status.pen_node_id.as_deref(),
            Some("aaaaaaaaaaaaaaaaaaaaaaaaaa")
        );
        assert_eq!(
            status.mesh_id.as_deref(),
            Some("mmmmmmmmmmmmmmmmmmmmmmmmmm")
        );
        assert_eq!(status.linked_machines, 2);
        assert_eq!(status.paired_devices, 1);
        assert_eq!(status.relay_mode, ConnectRelayMode::DirectAndRelay);
        assert_eq!(status.account.status, AccountAuthStatus::SignedIn);
        assert!(!status.account.anonymous_mode);
        assert_eq!(status.account.account_id.as_deref(), Some("acct-42"));
    }

    #[tokio::test]
    async fn status_reports_offline_and_anonymous_when_host_and_pen_are_down() {
        let dir = tempfile::tempdir().unwrap();
        let (pen, _) = MockPen::new(|_| Err(PenControlError::NotRunning("no pen".into())));
        let outcome = execute_with_transport(dir.path(), &ConnectCommand::Status, &pen).await;
        let CliOutcome::Applied(val) = outcome else {
            panic!("expected Applied, got {outcome:?}");
        };
        let status: ConnectStatus = serde_json::from_value(val).unwrap();
        assert!(!status.host_running);
        assert_eq!(status.relay_mode, ConnectRelayMode::Offline);
        assert_eq!(status.account.status, AccountAuthStatus::Anonymous);
        assert!(status.account.anonymous_mode);
    }

    #[tokio::test]
    async fn invite_enforces_ttl_bounds_and_returns_valid_connect_invite() {
        let dir = tempfile::tempdir().unwrap();
        let (pen, seen) = MockPen::new(|req| {
            assert_eq!(req["op"], "invite");
            assert_eq!(req["ttlMs"], 900_000);
            Ok(json!({
                "id": "inv_123456",
                "token": "pen1:JOIN_SECRET_XYZ",
                "meshId": "mmmmmmmmmmmmmmmmmmmmmmmmmm",
                "expiresAt": "2026-12-01T15:00:00Z"
            }))
        });

        let bad_low =
            execute_with_transport(dir.path(), &ConnectCommand::Invite { ttl_secs: 10 }, &pen)
                .await;
        assert!(
            matches!(bad_low, CliOutcome::Error { ref code, .. } if code == "invalid_arguments")
        );

        let bad_high = execute_with_transport(
            dir.path(),
            &ConnectCommand::Invite { ttl_secs: 99_999 },
            &pen,
        )
        .await;
        assert!(
            matches!(bad_high, CliOutcome::Error { ref code, .. } if code == "invalid_arguments")
        );
        assert!(seen.lock().unwrap().is_empty());

        let ok =
            execute_with_transport(dir.path(), &ConnectCommand::Invite { ttl_secs: 900 }, &pen)
                .await;
        let CliOutcome::Applied(val) = ok else {
            panic!("expected Applied, got {ok:?}");
        };
        let invite: ConnectInvite = serde_json::from_value(val).unwrap();
        assert_eq!(invite.invite_id, "inv_123456");
        assert_eq!(invite.code, "pen1:JOIN_SECRET_XYZ");
        assert_eq!(invite.status, ConnectInviteStatus::Active);
        assert!(invite.single_use);
    }

    #[tokio::test]
    async fn join_extracts_uri_token_and_never_echoes_secret_on_error() {
        let dir = tempfile::tempdir().unwrap();
        let (pen, seen) = MockPen::new(|req| {
            assert_eq!(req["op"], "join");
            assert_eq!(req["token"], "tok_canary_123");
            assert_eq!(req["name"], "Build Mac");
            Ok(json!({
                "self": "bbbbbbbbbbbbbbbbbbbbbbbbbb",
                "meshId": "mmmmmmmmmmmmmmmmmmmmmmmmmm",
                "members": [
                    {"nodeId": "aaaaaaaaaaaaaaaaaaaaaaaaaa"},
                    {"nodeId": "bbbbbbbbbbbbbbbbbbbbbbbbbb"}
                ]
            }))
        });

        let ok = execute_with_transport(
            dir.path(),
            &ConnectCommand::Join {
                token: "goat2://connect/join?token=tok_canary_123".into(),
                name: Some("Build Mac".into()),
            },
            &pen,
        )
        .await;
        let CliOutcome::Applied(val) = ok else {
            panic!("expected Applied, got {ok:?}");
        };
        let joined: ConnectJoinResult = serde_json::from_value(val).unwrap();
        assert!(joined.joined);
        assert_eq!(joined.member_count, 2);
        assert_eq!(seen.lock().unwrap().len(), 1);

        // Error from Pen echoing the raw token must be scrubbed.
        let (err_pen, _) = MockPen::new(|req| {
            Err(PenControlError::Refused(format!(
                "invalid token {}",
                req["token"].as_str().unwrap_or_default()
            )))
        });
        let err = execute_with_transport(
            dir.path(),
            &ConnectCommand::Join {
                token: "SUPER_SECRET_JOIN_TOKEN_777".into(),
                name: None,
            },
            &err_pen,
        )
        .await;
        match err {
            CliOutcome::Error { code, message } => {
                assert_eq!(code, "pen_refused");
                assert!(
                    !message.contains("SUPER_SECRET_JOIN_TOKEN_777"),
                    "secret leaked: {message}"
                );
            }
            other => panic!("expected Error, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn login_supports_google_github_apple_and_validates_url() {
        let dir = tempfile::tempdir().unwrap();
        for provider in [
            AccountProvider::Google,
            AccountProvider::Github,
            AccountProvider::Apple,
        ] {
            let (pen, seen) = MockPen::new(move |req| {
                assert_eq!(req["op"], "account.login");
                assert_eq!(req["provider"], provider.as_str());
                Ok(json!({
                    "verificationUri": "https://accounts.example.com/device",
                    "userCode": "GOAT-9876",
                    "expiresAt": "2026-12-01T16:00:00Z",
                    "account": {
                        "accountId": "acct-99",
                        "sub": format!("{}-sub", provider.as_str()),
                        "email": "dev@example.com",
                        "provider": provider.as_str(),
                        "loginUrl": "https://accounts.example.com"
                    }
                }))
            });

            let outcome = execute_with_transport(
                dir.path(),
                &ConnectCommand::Login {
                    provider,
                    login_url: Some("https://accounts.example.com".into()),
                },
                &pen,
            )
            .await;
            let CliOutcome::Applied(val) = outcome else {
                panic!("expected Applied for {provider}, got {outcome:?}");
            };
            let start: ConnectLoginStart = serde_json::from_value(val).unwrap();
            assert_eq!(start.provider, provider);
            assert_eq!(start.user_code.as_deref(), Some("GOAT-9876"));
            assert_eq!(start.account.status, AccountAuthStatus::SignedIn);
            assert_eq!(seen.lock().unwrap().len(), 1);
        }

        // Loopback HTTP is allowed; remote HTTP is rejected.
        assert!(validate_login_url("http://127.0.0.1:8787").is_ok());
        assert!(validate_login_url("http://localhost:3000").is_ok());
        assert!(validate_login_url("http://remote.example.com").is_err());
        assert!(validate_login_url("javascript:alert(1)").is_err());
        assert!(validate_login_url("https://user:pass@accounts.example.com").is_err());
    }

    #[tokio::test]
    async fn logout_clears_local_state_and_delete_account_handles_cascade_and_approval() {
        let dir = tempfile::tempdir().unwrap();
        let signed_in = AccountState {
            status: AccountAuthStatus::SignedIn,
            account_id: Some("acct-1".into()),
            profile: None,
            mesh_id: Some("mesh-1".into()),
            login_url: Some("https://accounts.example.com".into()),
            bound_at: Some("2026-12-01T10:00:00Z".into()),
            entitlement: Some(EntitlementSnapshot {
                account_id: Some("acct-1".into()),
                tier: EntitlementTier::Free,
                relay_allowed: true,
                monthly_cap_bytes: 1024,
                monthly_used_bytes: 0,
                month_utc: "2026-12".into(),
                control_rate_bps: 1024,
                control_burst_bytes: 4096,
                issued_at: None,
                expires_at: None,
                verified: true,
            }),
            anonymous_mode: false,
        };
        save_local_account_state(dir.path(), &signed_in).unwrap();
        assert_eq!(
            load_local_account_state(dir.path()).status,
            AccountAuthStatus::SignedIn
        );

        let (pen, _) = MockPen::new(|_| Ok(json!({"ok": true})));
        let out = execute_with_transport(
            dir.path(),
            &ConnectCommand::Logout {
                delete_account: false,
            },
            &pen,
        )
        .await;
        assert!(matches!(out, CliOutcome::Applied(_)));
        assert_eq!(
            load_local_account_state(dir.path()).status,
            AccountAuthStatus::Anonymous
        );

        // Delete account requiring human approval returns exit code 2 (NeedsApproval).
        let (approval_pen, _) = MockPen::new(|req| {
            assert_eq!(req["op"], "account.delete");
            Ok(json!({
                "needsApproval": true,
                "handoffId": "hoff-del-1",
                "message": "Confirm deletion in desktop app"
            }))
        });
        let approval = execute_with_transport(
            dir.path(),
            &ConnectCommand::Logout {
                delete_account: true,
            },
            &approval_pen,
        )
        .await;
        assert_eq!(approval.exit_code(), crate::cli::EXIT_NEEDS_APPROVAL);

        // Delete account accepted by Pen completes cleanly.
        save_local_account_state(dir.path(), &signed_in).unwrap();
        let (delete_pen, _) = MockPen::new(|req| {
            assert_eq!(req["op"], "account.delete");
            Ok(json!({ "ok": true, "deleted": false }))
        });
        let deleted = execute_with_transport(
            dir.path(),
            &ConnectCommand::Logout {
                delete_account: true,
            },
            &delete_pen,
        )
        .await;
        let CliOutcome::Applied(val) = deleted else {
            panic!("expected Applied, got {deleted:?}");
        };
        let action: ConnectActionResult = serde_json::from_value(val).unwrap();
        assert_eq!(action.action, "delete-account");
        assert_eq!(action.account.unwrap().status, AccountAuthStatus::Deleting);
        assert!(!account_state_path(dir.path()).exists());
    }

    #[tokio::test]
    async fn unbind_leave_and_revoke_enforce_guards_and_send_expected_ops() {
        let dir = tempfile::tempdir().unwrap();
        let (pen, seen) = MockPen::new(|req| match req["op"].as_str() {
            Some("account-unbind") => Ok(json!({"status": {"meshId": "mesh-abc"}})),
            Some("ls") => Ok(json!({
                "self": "aaaaaaaaaaaaaaaaaaaaaaaaaa",
                "meshId": "mesh-abc",
                "account": {"sub": "s1"},
                "members": [
                    {"nodeId": "aaaaaaaaaaaaaaaaaaaaaaaaaa", "signPub": "self-pub", "self": true},
                    {"nodeId": "bbbbbbbbbbbbbbbbbbbbbbbbbb", "signPub": "peer-pub", "self": false}
                ]
            })),
            Some("leave") => Ok(json!({"results": []})),
            Some("revoke") => {
                assert_eq!(req["subject"], "peer-pub");
                Ok(json!({"results": []}))
            }
            other => panic!("unexpected op {other:?}"),
        });

        // Unbind succeeds.
        let unbind = execute_with_transport(dir.path(), &ConnectCommand::Unbind, &pen).await;
        assert!(matches!(unbind, CliOutcome::Applied(_)));

        // Leave without --force on a multi-member bound mesh requires confirmation (exit 2).
        let guarded_leave =
            execute_with_transport(dir.path(), &ConnectCommand::Leave { force: false }, &pen).await;
        assert_eq!(guarded_leave.exit_code(), crate::cli::EXIT_NEEDS_APPROVAL);

        // Leave with --force invokes Pen `leave`.
        let forced_leave =
            execute_with_transport(dir.path(), &ConnectCommand::Leave { force: true }, &pen).await;
        assert!(matches!(forced_leave, CliOutcome::Applied(_)));

        // Revoking self is refused before calling Pen `revoke`.
        let revoke_self = execute_with_transport(
            dir.path(),
            &ConnectCommand::Revoke {
                target_id: "aaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
            },
            &pen,
        )
        .await;
        assert!(
            matches!(revoke_self, CliOutcome::Error { ref code, .. } if code == "cannot_revoke_self")
        );

        // Revoking a peer nodeId resolves its signPub and revokes cleanly.
        let revoke_peer = execute_with_transport(
            dir.path(),
            &ConnectCommand::Revoke {
                target_id: "bbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
            },
            &pen,
        )
        .await;
        let CliOutcome::Applied(val) = revoke_peer else {
            panic!("expected Applied, got {revoke_peer:?}");
        };
        let rev: ConnectRevokeResult = serde_json::from_value(val).unwrap();
        assert_eq!(rev.target_id, "bbbbbbbbbbbbbbbbbbbbbbbbbb");
        assert!(rev.revoked);
        assert!(seen.lock().unwrap().iter().any(|r| r["op"] == "revoke"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn unix_pen_control_transport_round_trips_over_real_socket() {
        use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

        let dir = tempfile::Builder::new()
            .prefix("p10pen")
            .tempdir_in("/tmp")
            .unwrap();
        let data = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::create_dir_all(data.join("pen")).unwrap();
        std::fs::write(data.join("pen/channel"), "release\n").unwrap();
        let listener = tokio::net::UnixListener::bind(data.join("pen/control.sock")).unwrap();

        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            let req: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(req["op"], "ls");
            let reply = json!({
                "self": "aaaaaaaaaaaaaaaaaaaaaaaaaa",
                "meshId": "mmmmmmmmmmmmmmmmmmmmmmmmmm",
                "relay": "",
                "uplink": "down",
                "members": [{"nodeId": "aaaaaaaaaaaaaaaaaaaaaaaaaa", "self": true}]
            });
            reader
                .get_mut()
                .write_all(format!("{reply}\n").as_bytes())
                .await
                .unwrap();
        });

        let outcome = execute(&data, &ConnectCommand::Status).await;
        server.await.unwrap();

        let CliOutcome::Applied(val) = outcome else {
            panic!("expected Applied, got {outcome:?}");
        };
        let status: ConnectStatus = serde_json::from_value(val).unwrap();
        assert_eq!(
            status.pen_node_id.as_deref(),
            Some("aaaaaaaaaaaaaaaaaaaaaaaaaa")
        );
        assert_eq!(
            status.mesh_id.as_deref(),
            Some("mmmmmmmmmmmmmmmmmmmmmmmmmm")
        );
        assert_eq!(status.relay_mode, ConnectRelayMode::DisabledAnonymous);
    }
}
