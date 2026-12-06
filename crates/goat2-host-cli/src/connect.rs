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
    ConnectRevokeResult, ConnectStatus, EarlyAccessRedeemResult, EarlyAccessState,
    EntitlementSnapshot, EntitlementTier, MAX_ACCOUNT_IDENTITIES, OwnerProfile,
    normalize_early_access_code,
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

const PEN_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const PEN_READ_TIMEOUT: Duration = Duration::from_secs(5);
const PEN_INVITE_TIMEOUT: Duration = Duration::from_secs(10);
const PEN_MUTATION_TIMEOUT: Duration = Duration::from_secs(60);
const PEN_LOGIN_WAIT_TIMEOUT: Duration = Duration::from_secs(600);
const PEN_ANSWER_CAP: u64 = 256 * 1024;

/// Mandatory single-line credential-rotation warning appended to `ConnectRevokeResult::message`
/// when `--compromised` is set.
pub(crate) const COMPROMISED_ROTATION_WARNING: &str = "ACTION REQUIRED: Rotate SSH keys, provider API tokens/secrets, webhook signing secrets, and re-issue guest share links or credentials exposed to this node; review linked account sessions.";

/// Returns the Pen control-socket request/reply timeout for a given control op.
pub fn timeout_for_op(op: &str) -> Duration {
    match op {
        "status" | "ls" | "account.status" => PEN_READ_TIMEOUT,
        "invite" => PEN_INVITE_TIMEOUT,
        "join"
        | "leave"
        | "revoke"
        | "account-unbind"
        | "login-bind"
        | "account.login"
        | "account.logout"
        | "account.delete"
        | "account.early_access.redeem" => PEN_MUTATION_TIMEOUT,
        "account.login.complete" => PEN_LOGIN_WAIT_TIMEOUT,
        _ => PEN_READ_TIMEOUT,
    }
}

/// Returns the Pen control-socket request/reply timeout for a full JSON control request.
///
/// `account.login.complete` and blocking `account.login` (`wait: true`) wait for browser/device
/// approval and therefore get [`PEN_LOGIN_WAIT_TIMEOUT`] (600s) instead of the shorter mutation
/// timeout.
pub fn timeout_for_request(request: &Value) -> Duration {
    let op = request.get("op").and_then(Value::as_str).unwrap_or("");
    if op == "account.login.complete"
        || (op == "account.login" && request.get("wait").and_then(Value::as_bool) == Some(true))
    {
        return PEN_LOGIN_WAIT_TIMEOUT;
    }
    timeout_for_op(op)
}

/// Parsed `goat2 connect` subcommand.
#[derive(Clone, PartialEq, Eq)]
pub enum ConnectCommand {
    Status,
    Invite {
        ttl_secs: u64,
        phone: bool,
    },
    Join {
        token: String,
        name: Option<String>,
    },
    Login {
        provider: AccountProvider,
        login_url: Option<String>,
        wait: bool,
    },
    Logout {
        delete_account: bool,
        confirm_delete: bool,
    },
    Unbind,
    Leave {
        force: bool,
    },
    Revoke {
        target_id: String,
        compromised: bool,
    },
    Redeem {
        code: String,
        login_url: Option<String>,
    },
}

impl fmt::Debug for ConnectCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Status => f.write_str("Status"),
            Self::Invite { ttl_secs, phone } => f
                .debug_struct("Invite")
                .field("ttl_secs", ttl_secs)
                .field("phone", phone)
                .finish(),
            Self::Join { name, .. } => f
                .debug_struct("Join")
                .field("token", &"<redacted>")
                .field("name", name)
                .finish(),
            Self::Login {
                provider,
                login_url,
                wait,
            } => f
                .debug_struct("Login")
                .field("provider", provider)
                .field("login_url", login_url)
                .field("wait", wait)
                .finish(),
            Self::Logout {
                delete_account,
                confirm_delete,
            } => f
                .debug_struct("Logout")
                .field("delete_account", delete_account)
                .field("confirm_delete", confirm_delete)
                .finish(),
            Self::Unbind => f.write_str("Unbind"),
            Self::Leave { force } => f.debug_struct("Leave").field("force", force).finish(),
            Self::Revoke {
                target_id,
                compromised,
            } => f
                .debug_struct("Revoke")
                .field("target_id", target_id)
                .field("compromised", compromised)
                .finish(),
            Self::Redeem { login_url, .. } => f
                .debug_struct("Redeem")
                .field("code", &"<redacted>")
                .field("login_url", login_url)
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

/// One request line to the node's control socket and its answer line. goat2_mesh::pen::connect checks the node's
/// channel first and, on Windows, that the socket admits this user alone (it bridges Pen's AF_UNIX socket there).
async fn call_pen_socket(
    node: &goat2_mesh::pen::PenNode,
    request: Value,
) -> Result<Value, PenControlError> {
    use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};

    use goat2_mesh::pen::ControlError;

    let sock_path = node.socket_path();
    let op_timeout = timeout_for_request(&request);
    let stream = tokio::time::timeout(PEN_CONNECT_TIMEOUT, goat2_mesh::pen::connect(node))
        .await
        .map_err(|_| {
            PenControlError::Transport("timed out connecting to Pen control socket".into())
        })?
        .map_err(|err| match err {
            ControlError::Node(e) => PenControlError::NotRunning(e.to_string()),
            ControlError::NoNode(_) => PenControlError::NotRunning(format!(
                "no Pen node answers at {} (start it before running connect commands)",
                sock_path.display()
            )),
            other => PenControlError::Transport(format!("Pen control socket error: {other}")),
        })?;

    let mut payload = serde_json::to_vec(&request)
        .map_err(|err| PenControlError::Transport(format!("encode Pen request: {err}")))?;
    payload.push(b'\n');

    let (read_half, mut write_half) = tokio::io::split(stream);
    let mut reader = BufReader::new(read_half);

    let line = tokio::time::timeout(op_timeout, async {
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
    // Structured cascade replies (e.g. `account.delete`) carry both `steps` and `error` on partial
    // failure so callers can report incomplete steps rather than collapsing into a bare error.
    if value.get("steps").is_none()
        && let Some(err_msg) = value.get("error").and_then(Value::as_str)
    {
        if err_msg.to_ascii_lowercase().contains("unknown op") {
            return Err(PenControlError::UnsupportedOp(err_msg.to_owned()));
        }
        return Err(PenControlError::Refused(err_msg.to_owned()));
    }
    Ok(value)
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
        ConnectCommand::Invite { ttl_secs, phone } => {
            if *phone {
                execute_phone_invite(data_dir, *ttl_secs).await
            } else {
                execute_invite(*ttl_secs, transport).await
            }
        }
        ConnectCommand::Join { token, name } => {
            execute_join(token, name.as_deref(), transport).await
        }
        ConnectCommand::Login {
            provider,
            login_url,
            wait,
        } => execute_login(data_dir, *provider, login_url.as_deref(), *wait, transport).await,
        ConnectCommand::Logout {
            delete_account,
            confirm_delete,
        } => execute_logout(data_dir, *delete_account, *confirm_delete, transport).await,
        ConnectCommand::Unbind => execute_unbind(data_dir, transport).await,
        ConnectCommand::Leave { force } => execute_leave(data_dir, *force, transport).await,
        ConnectCommand::Revoke {
            target_id,
            compromised,
        } => Box::pin(execute_revoke(data_dir, target_id, *compromised, transport)).await,
        ConnectCommand::Redeem { code, login_url } => {
            execute_redeem(data_dir, code, login_url.as_deref(), transport).await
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
    use std::io::Write as _;

    let path = account_state_path(data_dir);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("create account state dir: {e}"))?;
    }
    let bytes =
        serde_json::to_vec_pretty(state).map_err(|e| format!("serialize account state: {e}"))?;
    let tmp = path.with_extension(format!("json.tmp.{}", uuid::Uuid::new_v4().simple()));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    let mut file = opts
        .open(&tmp)
        .map_err(|e| format!("create account state temp file: {e}"))?;
    if let Err(err) = file.write_all(&bytes).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("write account state: {err}"));
    }
    drop(file);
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
    if ms <= 0 {
        return None;
    }
    DateTime::<Utc>::from_timestamp_millis(ms)
        .map(|dt| dt.to_rfc3339_opts(SecondsFormat::Secs, true))
}

fn parse_rfc3339_or_millis(val: &Value) -> Option<String> {
    val.as_str()
        .map(str::trim)
        .filter(|s| goat2_contracts::serde_util::is_rfc3339(s))
        .map(str::to_owned)
        .or_else(|| val.as_i64().and_then(millis_to_rfc3339))
}

fn valid_trimmed_field(raw: &str, max_chars: usize) -> Option<String> {
    let trimmed = raw.trim();
    let count = trimmed.chars().count();
    if (1..=max_chars).contains(&count)
        && !trimmed
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
    {
        Some(trimmed.to_owned())
    } else {
        None
    }
}

fn valid_opt_email(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let count = trimmed.chars().count();
    if (3..=320).contains(&count)
        && !trimmed
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '\u{2028}' | '\u{2029}'))
        && trimmed
            .split_once('@')
            .is_some_and(|(local, domain)| !local.is_empty() && !domain.is_empty())
    {
        Some(trimmed.to_owned())
    } else {
        None
    }
}

fn valid_opt_http_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let count = trimmed.chars().count();
    let lower = trimmed.get(..8).unwrap_or(trimmed).to_ascii_lowercase();
    if (1..=2048).contains(&count)
        && (lower.starts_with("https://") || lower.starts_with("http://"))
        && !trimmed
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '\u{2028}' | '\u{2029}'))
    {
        Some(trimmed.to_owned())
    } else {
        None
    }
}

/// Parses external identities from a Pen payload without fabricating a default provider
/// or inventing `verified: true`.
fn parse_identities(
    obj: &Value,
    fallback_sub: Option<&str>,
    fallback_email: Option<&str>,
    fallback_display_name: Option<&str>,
    fallback_linked_at: Option<&str>,
) -> Option<Vec<AccountIdentity>> {
    if let Some(arr) = obj
        .get("identities")
        .or_else(|| obj.get("account_identities"))
        .and_then(Value::as_array)
    {
        let mut out = Vec::with_capacity(arr.len().min(MAX_ACCOUNT_IDENTITIES));
        for entry in arr.iter().take(MAX_ACCOUNT_IDENTITIES) {
            let Some(provider) = entry
                .get("provider")
                .and_then(Value::as_str)
                .and_then(|p| p.parse::<AccountProvider>().ok())
            else {
                continue;
            };
            let Some(provider_sub) = entry
                .get("providerSub")
                .or_else(|| entry.get("provider_sub"))
                .or_else(|| entry.get("sub"))
                .and_then(Value::as_str)
                .and_then(|s| valid_trimmed_field(s, 256))
            else {
                continue;
            };
            let email = entry
                .get("email")
                .and_then(Value::as_str)
                .and_then(valid_opt_email);
            let display_name = entry
                .get("displayName")
                .or_else(|| entry.get("display_name"))
                .and_then(Value::as_str)
                .and_then(|s| valid_trimmed_field(s, 128));
            let verified = entry
                .get("verified")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let linked_at = entry
                .get("linkedAt")
                .or_else(|| entry.get("linked_at"))
                .and_then(parse_rfc3339_or_millis);
            out.push(AccountIdentity {
                provider,
                provider_sub,
                email,
                display_name,
                verified,
                linked_at,
            });
        }
        return Some(out);
    }

    if let Some(provider) = obj
        .get("provider")
        .and_then(Value::as_str)
        .and_then(|p| p.parse::<AccountProvider>().ok())
    {
        let provider_sub = obj
            .get("providerSub")
            .or_else(|| obj.get("provider_sub"))
            .or_else(|| obj.get("sub"))
            .and_then(Value::as_str)
            .or(fallback_sub)
            .and_then(|s| valid_trimmed_field(s, 256));
        let Some(provider_sub) = provider_sub else {
            return Some(Vec::new());
        };
        let verified = obj
            .get("verified")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        return Some(vec![AccountIdentity {
            provider,
            provider_sub,
            email: fallback_email.map(str::to_owned),
            display_name: fallback_display_name.map(str::to_owned),
            verified,
            linked_at: fallback_linked_at.map(str::to_owned),
        }]);
    }

    None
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
            .and_then(|s| valid_trimmed_field(s, 256));
        let email = acct
            .get("email")
            .and_then(Value::as_str)
            .and_then(valid_opt_email);
        let login_url = acct
            .get("loginUrl")
            .and_then(Value::as_str)
            .and_then(valid_opt_http_url);
        let account_id = non_empty_id(acct.get("accountId").and_then(Value::as_str))
            .or_else(|| non_empty_id(sub.as_deref()));
        let explicit_display_name = acct
            .get("displayName")
            .and_then(Value::as_str)
            .and_then(|s| valid_trimmed_field(s, 128));
        let display_name = explicit_display_name
            .clone()
            .or_else(|| email.clone())
            .or_else(|| account_id.clone())
            .unwrap_or_else(|| "Account Owner".to_owned());
        let bound_at = acct
            .get("boundAt")
            .and_then(parse_rfc3339_or_millis)
            .or_else(|| fallback.bound_at.clone());
        let entitlement = pen_val
            .get("entitlement")
            .and_then(|v| serde_json::from_value::<EntitlementSnapshot>(v.clone()).ok())
            .or_else(|| fallback.entitlement.clone());
        let identities = parse_identities(
            acct,
            sub.as_deref(),
            email.as_deref(),
            explicit_display_name.as_deref(),
            bound_at.as_deref(),
        )
        .unwrap_or_default();
        let deleting = acct.get("deleting").and_then(Value::as_bool) == Some(true);
        let explicitly_unbound = acct.get("bound").and_then(Value::as_bool) == Some(false);
        if !deleting && explicitly_unbound && account_id.is_none() && identities.is_empty() {
            return AccountState {
                mesh_id: mesh_id
                    .and_then(|m| non_empty_id(Some(m)))
                    .or_else(|| fallback.mesh_id.clone()),
                login_url: login_url.or_else(|| fallback.login_url.clone()),
                entitlement,
                ..AccountState::anonymous()
            };
        }
        let status = if deleting {
            AccountAuthStatus::Deleting
        } else if account_id.is_some() || !identities.is_empty() {
            AccountAuthStatus::SignedIn
        } else {
            AccountAuthStatus::Anonymous
        };
        let profile = account_id.as_ref().map(|aid| OwnerProfile {
            account_id: aid.clone(),
            display_name,
            email: email.clone(),
            avatar_url: None,
            identities,
            created_at: None,
            updated_at: None,
        });
        return AccountState {
            status,
            account_id,
            profile,
            mesh_id: mesh_id
                .and_then(|m| non_empty_id(Some(m)))
                .or_else(|| fallback.mesh_id.clone()),
            login_url: login_url.or_else(|| fallback.login_url.clone()),
            bound_at,
            entitlement,
            anonymous_mode: status == AccountAuthStatus::Anonymous,
        };
    }

    let mut state = fallback.clone();
    if state.mesh_id.is_none()
        && let Some(mid) = mesh_id.and_then(|m| non_empty_id(Some(m)))
    {
        state.mesh_id = Some(mid);
    }
    if let Some(ent) = pen_val
        .get("entitlement")
        .and_then(|v| serde_json::from_value::<EntitlementSnapshot>(v.clone()).ok())
    {
        state.entitlement = Some(ent);
    }
    state
}

/// Merges Pen's live `account.status` response onto the base account state from `ls`/local storage.
fn merge_account_status(
    acct_status: &Value,
    base: &AccountState,
    mesh_id: Option<&str>,
) -> AccountState {
    if let Some(acct_val) = acct_status.get("accountState")
        && let Ok(parsed) = serde_json::from_value::<AccountState>(acct_val.clone())
    {
        return parsed;
    }
    if let Ok(parsed) = serde_json::from_value::<AccountState>(acct_status.clone()) {
        return parsed;
    }

    let deleting = acct_status
        .get("deleting")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let bound = acct_status.get("bound").and_then(Value::as_bool);
    let live_mesh_id = non_empty_id(acct_status.get("meshId").and_then(Value::as_str))
        .or_else(|| mesh_id.and_then(|m| non_empty_id(Some(m))))
        .or_else(|| base.mesh_id.clone());
    let sub = acct_status
        .get("sub")
        .and_then(Value::as_str)
        .and_then(|s| valid_trimmed_field(s, 256));
    let live_account_id = non_empty_id(acct_status.get("accountId").and_then(Value::as_str))
        .or_else(|| non_empty_id(sub.as_deref()));
    let email = acct_status
        .get("email")
        .and_then(Value::as_str)
        .and_then(valid_opt_email);
    let login_url = acct_status
        .get("loginUrl")
        .and_then(Value::as_str)
        .and_then(valid_opt_http_url);
    let explicit_display_name = acct_status
        .get("displayName")
        .and_then(Value::as_str)
        .and_then(|s| valid_trimmed_field(s, 128));
    let bound_at = if bound == Some(false) {
        None
    } else {
        acct_status
            .get("boundAt")
            .and_then(parse_rfc3339_or_millis)
            .or_else(|| base.bound_at.clone())
    };
    let explicit_identities = parse_identities(
        acct_status,
        sub.as_deref(),
        email.as_deref(),
        explicit_display_name.as_deref(),
        bound_at.as_deref(),
    );
    let entitlement = acct_status
        .get("entitlement")
        .and_then(|v| serde_json::from_value::<EntitlementSnapshot>(v.clone()).ok())
        .or_else(|| base.entitlement.clone());

    let has_live_identities = explicit_identities
        .as_ref()
        .is_some_and(|list| !list.is_empty());

    if deleting || bound == Some(true) || live_account_id.is_some() || has_live_identities {
        let account_id = live_account_id.or_else(|| base.account_id.clone());
        let merged_email = email.or_else(|| base.profile.as_ref().and_then(|p| p.email.clone()));
        let merged_display_name = explicit_display_name
            .or_else(|| base.profile.as_ref().map(|p| p.display_name.clone()))
            .or_else(|| merged_email.clone())
            .or_else(|| account_id.clone())
            .unwrap_or_else(|| "Account Owner".to_owned());
        let merged_identities = explicit_identities
            .or_else(|| base.profile.as_ref().map(|p| p.identities.clone()))
            .unwrap_or_default();
        let profile = account_id.as_ref().map(|aid| OwnerProfile {
            account_id: aid.clone(),
            display_name: merged_display_name,
            email: merged_email,
            avatar_url: base.profile.as_ref().and_then(|p| p.avatar_url.clone()),
            identities: merged_identities,
            created_at: base.profile.as_ref().and_then(|p| p.created_at.clone()),
            updated_at: base.profile.as_ref().and_then(|p| p.updated_at.clone()),
        });
        return AccountState {
            status: if deleting {
                AccountAuthStatus::Deleting
            } else {
                AccountAuthStatus::SignedIn
            },
            account_id,
            profile,
            mesh_id: live_mesh_id,
            login_url: login_url.or_else(|| base.login_url.clone()),
            bound_at,
            entitlement,
            anonymous_mode: false,
        };
    }

    if acct_status.get("anonymousMode").and_then(Value::as_bool) == Some(true)
        || acct_status.get("status").and_then(Value::as_str) == Some("anonymous")
    {
        return AccountState {
            mesh_id: live_mesh_id,
            entitlement,
            ..AccountState::anonymous()
        };
    }

    let mut state = base.clone();
    if state.mesh_id.is_none() {
        state.mesh_id = live_mesh_id;
    }
    if bound == Some(false) {
        state.bound_at = None;
    }
    state.entitlement = entitlement;
    state
}

fn parse_relay_mode(val: &Value) -> Option<ConnectRelayMode> {
    if let Ok(parsed) = serde_json::from_value::<ConnectRelayMode>(val.clone()) {
        return Some(parsed);
    }
    match val.as_str()?.trim().to_ascii_lowercase().as_str() {
        "directonly" | "direct_only" | "direct-only" => Some(ConnectRelayMode::DirectOnly),
        "directandrelay" | "direct_and_relay" | "direct-and-relay" | "relay-active"
        | "relay_active" => Some(ConnectRelayMode::DirectAndRelay),
        "offline" => Some(ConnectRelayMode::Offline),
        "disabledanonymous"
        | "disabled_anonymous"
        | "disabled-anonymous"
        | "zero-relay-anonymous"
        | "zero_relay_anonymous" => Some(ConnectRelayMode::DisabledAnonymous),
        _ => None,
    }
}

fn determine_relay_mode(
    pen_reply: Option<&Value>,
    acct_status_reply: Option<&Value>,
    account: &AccountState,
) -> ConnectRelayMode {
    if let Some(explicit) = acct_status_reply
        .and_then(|v| v.get("relayMode"))
        .and_then(parse_relay_mode)
    {
        return explicit;
    }
    if let Some(explicit) = pen_reply
        .and_then(|v| v.get("relayMode"))
        .and_then(parse_relay_mode)
    {
        return explicit;
    }
    let Some(pen) = pen_reply else {
        return if acct_status_reply.is_none() {
            ConnectRelayMode::Offline
        } else if account.anonymous_mode || account.status == AccountAuthStatus::Anonymous {
            ConnectRelayMode::DisabledAnonymous
        } else {
            ConnectRelayMode::DirectOnly
        };
    };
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
        .or_else(|| acct_status_reply.and_then(|v| v.get("uplink").and_then(Value::as_str)))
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
    let acct_status_reply = if pen_reply.is_some() {
        transport.call(json!({ "op": "account.status" })).await.ok()
    } else {
        None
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
        .and_then(|v| non_empty_id(v.get("meshId").and_then(Value::as_str)))
        .or_else(|| {
            acct_status_reply
                .as_ref()
                .and_then(|v| non_empty_id(v.get("meshId").and_then(Value::as_str)))
        });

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

    let base_account = match &pen_reply {
        Some(pen) => parse_account_from_pen(pen, mesh_id.as_deref(), &local_account),
        None => local_account,
    };
    let account = match &acct_status_reply {
        Some(acct_status) => merge_account_status(acct_status, &base_account, mesh_id.as_deref()),
        None => base_account,
    };
    let relay_mode = determine_relay_mode(pen_reply.as_ref(), acct_status_reply.as_ref(), &account);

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

async fn execute_phone_invite(data_dir: &Path, ttl_secs: u64) -> CliOutcome {
    if ttl_secs != DEFAULT_INVITE_TTL_SECS {
        return CliOutcome::error(
            "invalid_arguments",
            "--ttl cannot be combined with --phone (phone pairing invites use a host-managed TTL)",
        );
    }

    let mut client = match crate::cli::client::HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(err) => return err,
    };
    let res = client.create_phone_invite().await;
    client.close().await;

    let phone_invite = match res {
        Ok(inv) => inv,
        Err(err) => return err,
    };

    let now = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
    CliOutcome::Applied(json!({
        "inviteId": phone_invite.invite_id,
        "kind": "phone",
        "qr": phone_invite.qr,
        "code": phone_invite.qr,
        "uri": phone_invite.qr,
        "createdAt": now,
        "expiresAt": phone_invite.expires_at,
        "singleUse": true,
        "status": ConnectInviteStatus::Active,
    }))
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

fn resolve_login_url(
    override_url: Option<&str>,
    env_url: Option<&str>,
) -> Result<String, CliOutcome> {
    let raw = override_url
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| env_url.map(str::trim).filter(|s| !s.is_empty()));
    let Some(raw) = raw else {
        return Err(CliOutcome::error(
            "login_service_unavailable",
            "No Pen 2 login service yet (Part 10); pass --login-url <https://...> or set GOAT2_LOGIN_URL.",
        ));
    };
    validate_login_url(raw).map_err(|msg| CliOutcome::error("invalid_login_url", msg))
}

fn emit_login_prompt_stderr(verification_uri: Option<&str>, user_code: Option<&str>) {
    match (verification_uri, user_code) {
        (Some(uri), Some(code)) => {
            eprintln!("Open: {uri}\nEnter code: {code}\nWaiting for sign-in approval...");
        }
        (Some(uri), None) => {
            eprintln!("Open: {uri}\nWaiting for sign-in approval...");
        }
        (None, Some(code)) => {
            eprintln!("Enter code: {code}\nWaiting for sign-in approval...");
        }
        (None, None) => {
            eprintln!("Waiting for sign-in approval...");
        }
    }
}

fn serialize_login_start(start: &ConnectLoginStart, secrets: &[String]) -> CliOutcome {
    match serde_json::to_value(start) {
        Ok(mut val) => {
            crate::control::redact_value(&mut val, secrets);
            CliOutcome::Applied(val)
        }
        Err(err) => CliOutcome::error(
            "serialization_error",
            scrub_text(&format!("failed to encode login response: {err}"), secrets),
        ),
    }
}

async fn execute_login(
    data_dir: &Path,
    provider: AccountProvider,
    login_url_override: Option<&str>,
    wait: bool,
    transport: &dyn PenControlTransport,
) -> CliOutcome {
    let env_url = std::env::var("GOAT2_LOGIN_URL").ok();
    let login_url = match resolve_login_url(login_url_override, env_url.as_deref()) {
        Ok(url) => url,
        Err(outcome) => return outcome,
    };

    let local_account = load_local_account_state(data_dir);
    let step1_val = match transport
        .call(json!({
            "op": "account.login",
            "provider": provider.as_str(),
            "loginUrl": login_url,
            "wait": false,
        }))
        .await
    {
        Ok(val) => val,
        Err(PenControlError::UnsupportedOp(_)) => {
            return CliOutcome::error(
                "unsupported_daemon_op",
                "running Pen daemon does not support account.login yet",
            );
        }
        Err(err) => return map_pen_error(err, &[]),
    };

    let device_code = step1_val
        .get("deviceCode")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let login_secrets: Vec<String> = device_code.iter().cloned().collect();
    let native_required = step1_val
        .get("nativeRequired")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let interval = step1_val
        .get("interval")
        .and_then(Value::as_u64)
        .filter(|&n| n > 0);
    let expires_in = step1_val
        .get("expiresIn")
        .and_then(Value::as_u64)
        .filter(|&n| n > 0);

    let step1_mesh_id = non_empty_id(step1_val.get("meshId").and_then(Value::as_str));
    let step1_fallback = if device_code.is_some() {
        AccountState {
            mesh_id: local_account.mesh_id.clone(),
            entitlement: local_account.entitlement.clone(),
            ..AccountState::anonymous()
        }
    } else {
        local_account
    };
    let mut step1_account =
        parse_account_from_pen(&step1_val, step1_mesh_id.as_deref(), &step1_fallback);
    if step1_account.login_url.is_none() {
        step1_account.login_url = Some(login_url.clone());
    }
    let step1_verification_uri = step1_val
        .get("verificationUri")
        .and_then(Value::as_str)
        .and_then(|u| validate_login_url(u).ok());
    let step1_user_code = step1_val
        .get("userCode")
        .and_then(Value::as_str)
        .and_then(|s| valid_trimmed_field(s, 64));
    let step1_expires_at = step1_val.get("expiresAt").and_then(parse_rfc3339_or_millis);

    if !wait
        || step1_account.status == AccountAuthStatus::SignedIn
        || native_required
        || device_code.is_none()
    {
        if step1_account.status == AccountAuthStatus::SignedIn && step1_account.account_id.is_some()
        {
            let _ = save_local_account_state(data_dir, &step1_account);
        }
        let start = ConnectLoginStart {
            provider,
            login_url,
            verification_uri: step1_verification_uri,
            user_code: step1_user_code,
            expires_at: step1_expires_at,
            account: step1_account,
        };
        return serialize_login_start(&start, &login_secrets);
    }

    let device_code = device_code.expect("checked Some above");
    emit_login_prompt_stderr(
        step1_verification_uri.as_deref(),
        step1_user_code.as_deref(),
    );

    let mut complete_req = json!({
        "op": "account.login.complete",
        "provider": provider.as_str(),
        "loginUrl": login_url,
        "deviceCode": device_code,
    });
    if let Some(ref code) = step1_user_code {
        complete_req["userCode"] = Value::String(code.clone());
    }
    if let Some(ref uri) = step1_verification_uri {
        complete_req["verificationUri"] = Value::String(uri.clone());
    }
    if let Some(secs) = interval {
        complete_req["interval"] = Value::from(secs);
    }
    if let Some(secs) = expires_in {
        complete_req["expiresIn"] = Value::from(secs);
    }

    let step2_val = match transport.call(complete_req).await {
        Ok(val) => val,
        Err(PenControlError::UnsupportedOp(_)) => {
            return CliOutcome::error(
                "unsupported_daemon_op",
                "running Pen daemon does not support account.login.complete; upgrade Pen or pass --no-wait",
            );
        }
        Err(err) => return map_pen_error(err, &login_secrets),
    };

    let step2_mesh_id =
        non_empty_id(step2_val.get("meshId").and_then(Value::as_str)).or(step1_mesh_id);
    let mut account = parse_account_from_pen(&step2_val, step2_mesh_id.as_deref(), &step1_account);
    if account.login_url.is_none() {
        account.login_url = Some(login_url.clone());
    }
    if account.status == AccountAuthStatus::SignedIn && account.account_id.is_some() {
        let _ = save_local_account_state(data_dir, &account);
    }
    let verification_uri = step2_val
        .get("verificationUri")
        .and_then(Value::as_str)
        .and_then(|u| validate_login_url(u).ok())
        .or(step1_verification_uri);
    let user_code = step2_val
        .get("userCode")
        .and_then(Value::as_str)
        .and_then(|s| valid_trimmed_field(s, 64))
        .or(step1_user_code);
    let expires_at = step2_val
        .get("expiresAt")
        .and_then(parse_rfc3339_or_millis)
        .or(step1_expires_at);

    let start = ConnectLoginStart {
        provider,
        login_url,
        verification_uri,
        user_code,
        expires_at,
        account,
    };
    serialize_login_start(&start, &login_secrets)
}

fn parse_early_access_state(
    val: Option<&Value>,
    relay_allowed: bool,
    redeemed: bool,
) -> EarlyAccessState {
    if !relay_allowed {
        return EarlyAccessState::Waitlist;
    }
    match val.and_then(Value::as_str).unwrap_or("") {
        "early_access" | "earlyAccess" => EarlyAccessState::EarlyAccess,
        "active" => EarlyAccessState::Active,
        "" if redeemed => EarlyAccessState::EarlyAccess,
        "" => EarlyAccessState::EarlyAccess,
        _ => EarlyAccessState::Waitlist,
    }
}

fn parse_entitlement_tier(val: Option<&Value>) -> EntitlementTier {
    match val
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "free" => EntitlementTier::Free,
        "pro" => EntitlementTier::Pro,
        "ultra" => EntitlementTier::Ultra,
        "team" => EntitlementTier::Team,
        "enterprise" => EntitlementTier::Enterprise,
        _ => EntitlementTier::Anonymous,
    }
}

async fn execute_redeem(
    data_dir: &Path,
    raw_code: &str,
    login_url_arg: Option<&str>,
    transport: &dyn PenControlTransport,
) -> CliOutcome {
    let Some(code) = normalize_early_access_code(raw_code) else {
        return CliOutcome::error(
            "invalid_early_access_code",
            "invalid early-access invite code; expected GOAT-XXXX-XXXX",
        );
    };
    let mut secrets: Vec<String> = vec![raw_code.to_owned(), code.clone()];
    let local = load_local_account_state(data_dir);
    let login_url = match login_url_arg {
        Some(raw) => match validate_login_url(raw) {
            Ok(u) => Some(u),
            Err(msg) => return CliOutcome::error("invalid_login_url", msg),
        },
        None => local.login_url.clone(),
    };
    let mut req = json!({
        "op": "account.early_access.redeem",
        "code": code,
    });
    if let Some(ref url) = login_url {
        req["loginUrl"] = Value::String(url.clone());
    }
    let val = match transport.call(req).await {
        Ok(val) => val,
        Err(PenControlError::UnsupportedOp(_)) => {
            return CliOutcome::error(
                "unsupported_daemon_op",
                "running Pen daemon does not support account.early_access.redeem; upgrade Pen",
            );
        }
        Err(err) => return map_pen_error(err, &secrets),
    };
    if let Some(raw_ent) = val.get("entitlement").and_then(Value::as_str) {
        secrets.push(raw_ent.to_owned());
    }
    let relay_allowed = val
        .get("relayAllowed")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let redeemed = val
        .get("redeemed")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let status = parse_early_access_state(val.get("status"), relay_allowed, redeemed);
    let tier = parse_entitlement_tier(val.get("tier"));
    let max_hosts = val
        .get("maxHosts")
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .filter(|&n| n > 0);
    let max_phones = val
        .get("maxPhones")
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .filter(|&n| n > 0);
    let allow_proxy = val
        .get("allowProxy")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let monthly_cap_bytes = val
        .get("capBytes")
        .or_else(|| val.get("monthlyCapBytes"))
        .and_then(Value::as_u64)
        .filter(|&n| n > 0);
    let redeemed_at = val.get("redeemedAt").and_then(parse_rfc3339_or_millis);
    let message = if relay_allowed {
        let mut details = vec![format!("status: {status}"), format!("tier: {tier}")];
        match (max_hosts, max_phones) {
            (Some(h), Some(p)) => details.push(format!("up to {h} hosts, {p} phones")),
            (Some(h), None) => details.push(format!("up to {h} hosts, unlimited phones")),
            (None, Some(p)) => details.push(format!("unlimited hosts, up to {p} phones")),
            (None, None) => details.push("unlimited hosts & phones".to_owned()),
        }
        if let Some(bytes) = monthly_cap_bytes {
            let gib = (bytes / (1024 * 1024 * 1024)).max(1);
            details.push(format!("{gib} GiB/mo"));
        } else {
            details.push("unlimited relay".to_owned());
        }
        format!("Early access unlocked ({}).", details.join(", "))
    } else {
        format!("Early access status updated ({status}).")
    };
    let result = EarlyAccessRedeemResult {
        status,
        relay_allowed,
        tier,
        max_hosts,
        max_phones,
        allow_proxy,
        monthly_cap_bytes,
        redeemed_at,
        message,
    };
    match serde_json::to_value(&result) {
        Ok(json_val) => CliOutcome::Applied(json_val),
        Err(err) => CliOutcome::error(
            "internal_error",
            scrub_text(
                &format!("serialize early-access redeem result: {err}"),
                &secrets,
            ),
        ),
    }
}

fn summarize_incomplete_delete_steps(val: &Value) -> String {
    let mut failed = Vec::new();
    let mut all = Vec::new();
    if let Some(steps) = val.get("steps").and_then(Value::as_array) {
        for step in steps {
            let name = step
                .get("step")
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            let status = step
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            let detail = step
                .get("detail")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let entry = match detail {
                Some(d) => format!("{name}={status} ({d})"),
                None => format!("{name}={status}"),
            };
            if !status.eq_ignore_ascii_case("ok") && !status.eq_ignore_ascii_case("skipped") {
                failed.push(entry.clone());
            }
            all.push(entry);
        }
    }
    if !failed.is_empty() {
        return scrub_text(
            &format!(
                "Account deletion did not complete; local account state preserved for retry. Failed steps: {}",
                failed.join("; ")
            ),
            &[],
        );
    }
    if !all.is_empty() {
        return scrub_text(
            &format!(
                "Account deletion did not complete; local account state preserved for retry. Steps: {}",
                all.join("; ")
            ),
            &[],
        );
    }
    if let Some(msg) = val
        .get("message")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return scrub_text(
            &format!(
                "Account deletion did not complete; local account state preserved for retry: {msg}"
            ),
            &[],
        );
    }
    "Account deletion did not complete; local account state preserved for retry.".to_owned()
}

async fn execute_logout(
    data_dir: &Path,
    delete_account: bool,
    confirm_delete: bool,
    transport: &dyn PenControlTransport,
) -> CliOutcome {
    if delete_account {
        if !confirm_delete {
            return CliOutcome::NeedsApproval {
                handoff_id: None,
                message: "Deleting your account is permanent and will revoke paired clients, unbind this mesh, and delete your remote account; re-run with --delete-account --confirm-delete to confirm.".to_owned(),
                details: Some(json!({
                    "action": "account.delete",
                    "irreversible": true,
                    "confirmFlag": "--confirm-delete",
                })),
            };
        }

        let delete_req = json!({
            "op": "account.delete",
            "deleteAccount": {
                "confirm": true,
                "confirmPhrase": "DELETE ACCOUNT",
            }
        });

        match transport.call(delete_req).await {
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
                            "confirmFlag": "--confirm-delete",
                        })
                    });
                    crate::control::redact_value(&mut details, &[]);
                    return CliOutcome::NeedsApproval {
                        handoff_id,
                        message: scrub_text(&message, &[]),
                        details: Some(details),
                    };
                }

                let completed = val.get("completed").and_then(Value::as_bool);
                let deleted = val.get("deleted").and_then(Value::as_bool);
                let is_complete =
                    completed == Some(true) || (completed.is_none() && deleted == Some(true));
                if !is_complete {
                    return CliOutcome::error(
                        "account_delete_incomplete",
                        summarize_incomplete_delete_steps(&val),
                    );
                }

                if let Err(err) = clear_local_account_state(data_dir) {
                    return CliOutcome::error("storage_error", scrub_text(&err, &[]));
                }
                let result = ConnectActionResult {
                    action: "delete-account".to_owned(),
                    ok: true,
                    message: val
                        .get("message")
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or("Account deleted and local session cleared.")
                        .trim()
                        .to_owned(),
                    mesh_id: None,
                    target_id: None,
                    account: Some(AccountState::anonymous()),
                };
                return serialize_outcome(&result);
            }
            Err(PenControlError::UnsupportedOp(_)) => {
                return CliOutcome::error(
                    "unsupported_daemon_op",
                    "running Pen daemon does not support account.delete yet",
                );
            }
            Err(PenControlError::Refused(msg))
                if msg.contains("approval_required") || msg.contains("needs_human") =>
            {
                return CliOutcome::NeedsApproval {
                    handoff_id: None,
                    message: scrub_text(&msg, &[]),
                    details: Some(json!({
                        "action": "account.delete",
                        "irreversible": true,
                        "confirmFlag": "--confirm-delete",
                    })),
                };
            }
            Err(err) => return map_pen_error(err, &[]),
        }
    }

    // Standard local sign-out: notify Pen FIRST, then clear local account state and report truthfully.
    let pen_reply = transport.call(json!({ "op": "account.logout" })).await;
    let (message, mesh_id) = match pen_reply {
        Ok(val) => {
            let mesh_bound = val
                .get("meshBound")
                .and_then(Value::as_bool)
                .or_else(|| val.get("bound").and_then(Value::as_bool));
            let relay_mode = val.get("relayMode").and_then(parse_relay_mode);
            let mesh_id = non_empty_id(val.get("meshId").and_then(Value::as_str));
            let msg = match (mesh_bound, relay_mode) {
                (Some(true), _) => {
                    "Signed out locally; mesh remains bound until you run 'goat2 connect unbind'."
                        .to_owned()
                }
                (
                    Some(false),
                    Some(ConnectRelayMode::DisabledAnonymous | ConnectRelayMode::DirectOnly),
                ) => "Signed out locally; switched to anonymous direct-only mode.".to_owned(),
                (Some(false), Some(mode)) => {
                    format!("Signed out locally (relay mode: {mode}).")
                }
                (Some(false), None) => {
                    "Signed out locally; mesh is unbound (run 'goat2 connect status' to verify relay mode).".to_owned()
                }
                (
                    None,
                    Some(ConnectRelayMode::DisabledAnonymous | ConnectRelayMode::DirectOnly),
                ) => "Signed out locally; switched to anonymous direct-only mode.".to_owned(),
                (None, _) => {
                    "Signed out locally; run 'goat2 connect status' to verify mesh binding and relay mode.".to_owned()
                }
            };
            (msg, mesh_id)
        }
        Err(PenControlError::UnsupportedOp(_)) => (
            "Signed out locally; running Pen daemon does not support account.logout so mesh binding remains unchanged until you run 'goat2 connect unbind'.".to_owned(),
            None,
        ),
        Err(PenControlError::NotRunning(_)) => (
            "Signed out locally; Pen daemon is not running so mesh binding was not modified."
                .to_owned(),
            None,
        ),
        Err(err) => return map_pen_error(err, &[]),
    };

    if let Err(err) = clear_local_account_state(data_dir) {
        return CliOutcome::error("storage_error", scrub_text(&err, &[]));
    }

    let result = ConnectActionResult {
        action: "logout".to_owned(),
        ok: true,
        message,
        mesh_id,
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

    let local = AccountState::anonymous();
    if let Err(err) = save_local_account_state(data_dir, &local) {
        return CliOutcome::error(
            "account_state_write_failed",
            format!("Unable to clear local account state: {err}"),
        );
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

fn sanitize_single_line_message(raw: &str) -> String {
    raw.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '\u{2028}' | '\u{2029}'))
        .collect()
}

fn format_compromised_revoke_message(base: &str) -> String {
    const MAX_MESSAGE_CHARS: usize = 512;
    let clean_base = sanitize_single_line_message(base);
    let suffix = COMPROMISED_ROTATION_WARNING;
    if clean_base.is_empty() {
        return suffix.to_owned();
    }
    let sep = " ";
    let combined = format!("{clean_base}{sep}{suffix}");
    if combined.chars().count() <= MAX_MESSAGE_CHARS {
        return combined;
    }
    let budget = MAX_MESSAGE_CHARS.saturating_sub(suffix.chars().count() + sep.len() + 3);
    let truncated: String = clean_base.chars().take(budget).collect();
    let truncated = truncated.trim_end();
    if truncated.is_empty() {
        suffix.to_owned()
    } else {
        format!("{truncated}...{sep}{suffix}")
    }
}

fn phone_revoke_frame(req_id: &str, target_id: &str) -> goat2_contracts::ClientFrame {
    goat2_contracts::ClientFrame::RemovePhones {
        req_id: req_id.to_owned(),
        client_request_id: req_id.to_owned(),
        phone_ids: vec![target_id.to_owned()],
    }
}

async fn execute_revoke(
    data_dir: &Path,
    raw_target: &str,
    compromised: bool,
    transport: &dyn PenControlTransport,
) -> CliOutcome {
    let target_id = match validate_target_id(raw_target) {
        Ok(id) => id,
        Err(msg) => return CliOutcome::error("invalid_target_id", msg),
    };

    // Resolve nodeId -> signPub when Pen's `ls` lists the target as a mesh member (or as an
    // already-revoked/departed member when `--compromised` is set).
    let mut subject = target_id.clone();
    let target_kind = "member".to_owned();
    if let Ok(ls) = transport.call(json!({ "op": "ls" })).await {
        let mut matched = false;
        if let Some(members) = ls.get("members").and_then(Value::as_array) {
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
                    matched = true;
                    break;
                }
            }
        }
        if !matched
            && compromised
            && let Some(revoked_list) = ls.get("revoked").and_then(Value::as_array)
        {
            for member in revoked_list {
                let node_id = member.get("nodeId").and_then(Value::as_str);
                let sign_pub = member.get("signPub").and_then(Value::as_str);
                if node_id == Some(target_id.as_str()) || sign_pub == Some(target_id.as_str()) {
                    if let Some(sp) = sign_pub.filter(|s| !s.is_empty()) {
                        subject = sp.to_owned();
                    }
                    break;
                }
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
        let mut client = match crate::cli::client::HostClient::connect(data_dir).await {
            Ok(client) => client,
            Err(err) => return err,
        };
        let req_id = client.next_id("remove-phone");
        let frame = phone_revoke_frame(&req_id, &target_id);
        let result = client
            .send_command(&req_id, &frame, crate::cli::client::COMMAND_TIMEOUT)
            .await;
        client.close().await;
        if let Err(err) = result {
            return err;
        }
        return serialize_outcome(&ConnectRevokeResult {
            message: format!("Revoked device {target_id}."),
            target_id,
            revoked: true,
            target_kind: "device".to_owned(),
        });
    }

    let mut req = json!({ "op": "revoke", "subject": subject });
    if compromised {
        req["compromised"] = Value::Bool(true);
    }
    let reply = match transport.call(req).await {
        Ok(val) => val,
        Err(err) => return map_pen_error(err, &[]),
    };

    let base_message = reply
        .get("message")
        .and_then(Value::as_str)
        .map(sanitize_single_line_message)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            if compromised {
                format!("Revoked compromised {target_kind} {target_id} and any keys it admitted.")
            } else {
                format!("Revoked {target_kind} {target_id}.")
            }
        });
    let message = if compromised {
        format_compromised_revoke_message(&base_message)
    } else {
        base_message
    };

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

        let (pen, seen) = MockPen::new(|req| match req["op"].as_str() {
            Some("ls") => Ok(json!({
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
                    "sub": "google-sub-42",
                    "loginUrl": "https://accounts.example.com"
                }
            })),
            Some("account.status") => Ok(json!({
                "bound": true,
                "accountId": "acct-42",
                "sub": "google-sub-42",
                "email": "owner@example.com",
                "provider": "google",
                "meshId": "mmmmmmmmmmmmmmmmmmmmmmmmmm",
                "loginUrl": "https://accounts.example.com",
                "deleting": false,
                "account_identities": [
                    {
                        "provider": "google",
                        "providerSub": "google-sub-42",
                        "email": "owner@example.com",
                        "verified": true
                    }
                ]
            })),
            other => panic!("unexpected op {other:?}"),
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
        let profile = status.account.profile.as_ref().unwrap();
        assert_eq!(profile.email.as_deref(), Some("owner@example.com"));
        assert_eq!(profile.identities.len(), 1);
        assert_eq!(profile.identities[0].provider, AccountProvider::Google);
        assert!(profile.identities[0].verified);
        let ops: Vec<String> = seen
            .lock()
            .unwrap()
            .iter()
            .filter_map(|r| r["op"].as_str().map(str::to_owned))
            .collect();
        assert_eq!(ops, vec!["ls", "account.status"]);
    }

    #[tokio::test]
    async fn status_merges_account_status_without_inventing_google_or_verified() {
        let dir = tempfile::tempdir().unwrap();

        // 1. Legacy ls account without provider/identities + unsupported account.status must not fabricate Google/verified.
        let (legacy_pen, _) = MockPen::new(|req| match req["op"].as_str() {
            Some("ls") => Ok(json!({
                "self": "aaaaaaaaaaaaaaaaaaaaaaaaaa",
                "meshId": "mmmmmmmmmmmmmmmmmmmmmmmmmm",
                "relay": "https://relay.example.com",
                "uplink": "up",
                "members": [{"nodeId": "aaaaaaaaaaaaaaaaaaaaaaaaaa", "self": true}],
                "account": {
                    "sub": "legacy-sub-1",
                    "loginUrl": "https://login.example.com"
                }
            })),
            Some("account.status") => Err(PenControlError::UnsupportedOp("unknown op".into())),
            other => panic!("unexpected op {other:?}"),
        });
        let CliOutcome::Applied(val) =
            execute_with_transport(dir.path(), &ConnectCommand::Status, &legacy_pen).await
        else {
            panic!("expected Applied");
        };
        let status: ConnectStatus = serde_json::from_value(val).unwrap();
        assert_eq!(status.account.account_id.as_deref(), Some("legacy-sub-1"));
        assert!(
            status.account.profile.unwrap().identities.is_empty(),
            "must not invent Google/verified identity when Pen omitted provider and identities"
        );

        // 2. Live account.status overrides canonical accountId, preserves verified=false, deleting, and relayMode.
        let (live_pen, _) = MockPen::new(|req| match req["op"].as_str() {
            Some("ls") => Ok(json!({
                "self": "aaaaaaaaaaaaaaaaaaaaaaaaaa",
                "meshId": "mmmmmmmmmmmmmmmmmmmmmmmmmm",
                "relay": "https://relay.example.com",
                "uplink": "up",
                "members": [{"nodeId": "aaaaaaaaaaaaaaaaaaaaaaaaaa", "self": true}],
                "account": {
                    "sub": "raw-oauth-sub"
                }
            })),
            Some("account.status") => Ok(json!({
                "bound": true,
                "accountId": "acct-canonical-7",
                "sub": "raw-oauth-sub",
                "provider": "github",
                "email": "dev@example.com",
                "loginUrl": "https://login.example.com",
                "deleting": true,
                "relayMode": "directOnly",
                "account_identities": [
                    {
                        "provider": "github",
                        "providerSub": "gh-777",
                        "email": "dev@example.com",
                        "verified": false,
                        "linkedAt": 1764000000000_i64
                    }
                ]
            })),
            other => panic!("unexpected op {other:?}"),
        });
        let CliOutcome::Applied(val) =
            execute_with_transport(dir.path(), &ConnectCommand::Status, &live_pen).await
        else {
            panic!("expected Applied");
        };
        let status: ConnectStatus = serde_json::from_value(val).unwrap();
        assert_eq!(
            status.account.account_id.as_deref(),
            Some("acct-canonical-7")
        );
        assert_eq!(status.account.status, AccountAuthStatus::Deleting);
        assert_eq!(status.relay_mode, ConnectRelayMode::DirectOnly);
        let profile = status.account.profile.unwrap();
        assert_eq!(profile.email.as_deref(), Some("dev@example.com"));
        assert_eq!(profile.identities.len(), 1);
        assert_eq!(profile.identities[0].provider, AccountProvider::Github);
        assert_eq!(profile.identities[0].provider_sub, "gh-777");
        assert!(!profile.identities[0].verified);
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

        let bad_low = execute_with_transport(
            dir.path(),
            &ConnectCommand::Invite {
                ttl_secs: 10,
                phone: false,
            },
            &pen,
        )
        .await;
        assert!(
            matches!(bad_low, CliOutcome::Error { ref code, .. } if code == "invalid_arguments")
        );

        let bad_high = execute_with_transport(
            dir.path(),
            &ConnectCommand::Invite {
                ttl_secs: 99_999,
                phone: false,
            },
            &pen,
        )
        .await;
        assert!(
            matches!(bad_high, CliOutcome::Error { ref code, .. } if code == "invalid_arguments")
        );
        assert!(seen.lock().unwrap().is_empty());

        let ok = execute_with_transport(
            dir.path(),
            &ConnectCommand::Invite {
                ttl_secs: 900,
                phone: false,
            },
            &pen,
        )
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
        for provider in [AccountProvider::Google, AccountProvider::Github] {
            let device_code_secret = format!("devcode_secret_{}_9911", provider.as_str());
            let expected_dc = device_code_secret.clone();
            let (pen, seen) = MockPen::new(move |req| match req["op"].as_str() {
                Some("account.login") => {
                    assert_eq!(req["provider"], provider.as_str());
                    assert_eq!(req["wait"], false);
                    Ok(json!({
                        "verificationUri": "https://accounts.example.com/device",
                        "userCode": "GOAT-9876",
                        "deviceCode": expected_dc,
                        "interval": 5,
                        "expiresIn": 600,
                        "expiresAt": "2026-12-01T16:00:00Z",
                        "account": {
                            "status": "signedOut"
                        }
                    }))
                }
                Some("account.login.complete") => {
                    assert_eq!(req["provider"], provider.as_str());
                    assert_eq!(req["loginUrl"], "https://accounts.example.com");
                    assert_eq!(req["deviceCode"], expected_dc);
                    assert_eq!(req["userCode"], "GOAT-9876");
                    assert_eq!(
                        req["verificationUri"],
                        "https://accounts.example.com/device"
                    );
                    assert_eq!(req["interval"], 5);
                    assert_eq!(req["expiresIn"], 600);
                    Ok(json!({
                        "account": {
                            "status": "signedIn",
                            "accountId": "acct-99",
                            "sub": format!("{}-sub", provider.as_str()),
                            "email": "dev@example.com",
                            "provider": provider.as_str(),
                            "loginUrl": "https://accounts.example.com"
                        }
                    }))
                }
                other => panic!("unexpected op {other:?}"),
            });

            let outcome = execute_with_transport(
                dir.path(),
                &ConnectCommand::Login {
                    provider,
                    login_url: Some("https://accounts.example.com".into()),
                    wait: true,
                },
                &pen,
            )
            .await;
            let CliOutcome::Applied(val) = outcome else {
                panic!("expected Applied for {provider}, got {outcome:?}");
            };
            assert!(
                !val.to_string().contains(&device_code_secret),
                "deviceCode must never appear in login response"
            );
            let start: ConnectLoginStart = serde_json::from_value(val).unwrap();
            assert_eq!(start.provider, provider);
            assert_eq!(
                start.verification_uri.as_deref(),
                Some("https://accounts.example.com/device")
            );
            assert_eq!(start.user_code.as_deref(), Some("GOAT-9876"));
            assert_eq!(start.expires_at.as_deref(), Some("2026-12-01T16:00:00Z"));
            assert_eq!(start.account.status, AccountAuthStatus::SignedIn);
            assert_eq!(start.account.account_id.as_deref(), Some("acct-99"));
            let ops: Vec<String> = seen
                .lock()
                .unwrap()
                .iter()
                .filter_map(|r| r["op"].as_str().map(str::to_owned))
                .collect();
            assert_eq!(ops, vec!["account.login", "account.login.complete"]);
        }

        // Apple Sign-In returns nativeRequired=true on step 1 and does not call account.login.complete.
        let (apple_pen, apple_seen) = MockPen::new(|req| {
            assert_eq!(req["op"], "account.login");
            assert_eq!(req["provider"], "apple");
            assert_eq!(req["wait"], false);
            Ok(json!({
                "nativeRequired": true,
                "account": { "status": "signedOut" }
            }))
        });
        let apple_outcome = execute_with_transport(
            dir.path(),
            &ConnectCommand::Login {
                provider: AccountProvider::Apple,
                login_url: Some("https://accounts.example.com".into()),
                wait: true,
            },
            &apple_pen,
        )
        .await;
        let CliOutcome::Applied(apple_val) = apple_outcome else {
            panic!("expected Applied for apple, got {apple_outcome:?}");
        };
        let apple_start: ConnectLoginStart = serde_json::from_value(apple_val).unwrap();
        assert_eq!(apple_start.provider, AccountProvider::Apple);
        assert_eq!(apple_seen.lock().unwrap().len(), 1);

        // Loopback HTTP is allowed; remote HTTP is rejected.
        assert!(validate_login_url("http://127.0.0.1:8787").is_ok());
        assert!(validate_login_url("http://localhost:3000").is_ok());
        assert!(validate_login_url("http://remote.example.com").is_err());
        assert!(validate_login_url("javascript:alert(1)").is_err());
        assert!(validate_login_url("https://user:pass@accounts.example.com").is_err());
    }

    #[tokio::test]
    async fn login_without_url_fails_and_unsupported_op_does_not_synthesize_url() {
        let dir = tempfile::tempdir().unwrap();

        // Pure resolver: missing override & missing/blank env must fail with login_service_unavailable.
        for (ov, env_v) in [(None, None), (None, Some("   ")), (Some(""), None)] {
            match resolve_login_url(ov, env_v) {
                Err(CliOutcome::Error { code, message }) => {
                    assert_eq!(code, "login_service_unavailable");
                    assert!(
                        !message.contains("accounts.goat.sh"),
                        "must never reference unowned default domain: {message}"
                    );
                }
                other => panic!("expected login_service_unavailable, got {other:?}"),
            }
        }
        assert_eq!(
            resolve_login_url(None, Some(" https://env.example.com/ ")).unwrap(),
            "https://env.example.com"
        );
        assert_eq!(
            resolve_login_url(
                Some("https://flag.example.com/"),
                Some("https://env.example.com")
            )
            .unwrap(),
            "https://flag.example.com"
        );

        // When GOAT2_LOGIN_URL is unset and --login-url is omitted, execute_login fails before calling Pen.
        if std::env::var("GOAT2_LOGIN_URL")
            .ok()
            .is_none_or(|v| v.trim().is_empty())
        {
            let (pen, seen) = MockPen::new(|_| panic!("Pen must not be called without login URL"));
            let outcome = execute_with_transport(
                dir.path(),
                &ConnectCommand::Login {
                    provider: AccountProvider::Google,
                    login_url: None,
                    wait: true,
                },
                &pen,
            )
            .await;
            match outcome {
                CliOutcome::Error { code, message } => {
                    assert_eq!(code, "login_service_unavailable");
                    assert!(!message.contains("accounts.goat.sh"));
                }
                other => panic!("expected login_service_unavailable, got {other:?}"),
            }
            assert!(seen.lock().unwrap().is_empty());
        }

        // When Pen returns UnsupportedOp for account.login, fail truthfully (never fabricate /auth/<provider>).
        let (unsupported_pen, _) =
            MockPen::new(|_| Err(PenControlError::UnsupportedOp("unknown op".into())));
        let unsupported = execute_with_transport(
            dir.path(),
            &ConnectCommand::Login {
                provider: AccountProvider::Github,
                login_url: Some("https://login.example.com".into()),
                wait: false,
            },
            &unsupported_pen,
        )
        .await;
        match unsupported {
            CliOutcome::Error { code, message } => {
                assert_eq!(code, "unsupported_daemon_op");
                assert!(message.contains("account.login"));
            }
            other => panic!("expected unsupported_daemon_op, got {other:?}"),
        }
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

        // 1. Standard logout when Pen reports meshBound=true must report truthfully.
        let (bound_pen, seen_logout) = MockPen::new(|req| {
            assert_eq!(req["op"], "account.logout");
            Ok(json!({
                "ok": true,
                "meshBound": true,
                "relayMode": "directAndRelay"
            }))
        });
        let bound_out = execute_with_transport(
            dir.path(),
            &ConnectCommand::Logout {
                delete_account: false,
                confirm_delete: false,
            },
            &bound_pen,
        )
        .await;
        let CliOutcome::Applied(bound_val) = bound_out else {
            panic!("expected Applied, got {bound_out:?}");
        };
        let bound_action: ConnectActionResult = serde_json::from_value(bound_val).unwrap();
        assert_eq!(
            bound_action.message,
            "Signed out locally; mesh remains bound until you run 'goat2 connect unbind'."
        );
        assert!(!bound_action.message.contains("switched to anonymous"));
        assert_eq!(seen_logout.lock().unwrap().len(), 1);
        assert_eq!(
            load_local_account_state(dir.path()).status,
            AccountAuthStatus::Anonymous
        );

        // 2. Standard logout when Pen reports meshBound=false & disabledAnonymous reports anonymous direct-only mode.
        save_local_account_state(dir.path(), &signed_in).unwrap();
        let (unbound_pen, _) = MockPen::new(|req| {
            assert_eq!(req["op"], "account.logout");
            Ok(json!({
                "ok": true,
                "meshBound": false,
                "relayMode": "disabledAnonymous"
            }))
        });
        let CliOutcome::Applied(unbound_val) = execute_with_transport(
            dir.path(),
            &ConnectCommand::Logout {
                delete_account: false,
                confirm_delete: false,
            },
            &unbound_pen,
        )
        .await
        else {
            panic!("expected Applied");
        };
        let unbound_action: ConnectActionResult = serde_json::from_value(unbound_val).unwrap();
        assert!(
            unbound_action
                .message
                .contains("switched to anonymous direct-only mode")
        );

        // 3. Standard logout when Pen doesn't support account.logout must not falsely claim anonymous mode.
        save_local_account_state(dir.path(), &signed_in).unwrap();
        let (old_pen, _) =
            MockPen::new(|_| Err(PenControlError::UnsupportedOp("unknown op".into())));
        let CliOutcome::Applied(old_val) = execute_with_transport(
            dir.path(),
            &ConnectCommand::Logout {
                delete_account: false,
                confirm_delete: false,
            },
            &old_pen,
        )
        .await
        else {
            panic!("expected Applied");
        };
        let old_action: ConnectActionResult = serde_json::from_value(old_val).unwrap();
        assert!(!old_action.message.contains("switched to anonymous"));
        assert!(old_action.message.contains("goat2 connect unbind"));

        // 4. Delete account WITHOUT --confirm-delete returns NeedsApproval (exit 2) WITHOUT calling Pen.
        save_local_account_state(dir.path(), &signed_in).unwrap();
        let (never_called_pen, never_seen) =
            MockPen::new(|_| panic!("Pen must not be called without --confirm-delete"));
        let unconfirmed = execute_with_transport(
            dir.path(),
            &ConnectCommand::Logout {
                delete_account: true,
                confirm_delete: false,
            },
            &never_called_pen,
        )
        .await;
        assert_eq!(unconfirmed.exit_code(), crate::cli::EXIT_NEEDS_APPROVAL);
        match unconfirmed {
            CliOutcome::NeedsApproval {
                message, details, ..
            } => {
                assert!(message.contains("--confirm-delete"), "{message}");
                let details = details.unwrap();
                assert_eq!(details["action"], "account.delete");
                assert_eq!(details["irreversible"], true);
                assert_eq!(details["confirmFlag"], "--confirm-delete");
            }
            other => panic!("expected NeedsApproval, got {other:?}"),
        }
        assert!(never_seen.lock().unwrap().is_empty());
        assert_eq!(
            load_local_account_state(dir.path()).status,
            AccountAuthStatus::SignedIn
        );

        // 5. Delete account WITH --confirm-delete when Pen requires additional approval returns exit code 2.
        let (approval_pen, _) = MockPen::new(|req| {
            assert_eq!(req["op"], "account.delete");
            assert_eq!(req["deleteAccount"]["confirm"], true);
            assert_eq!(req["deleteAccount"]["confirmPhrase"], "DELETE ACCOUNT");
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
                confirm_delete: true,
            },
            &approval_pen,
        )
        .await;
        assert_eq!(approval.exit_code(), crate::cli::EXIT_NEEDS_APPROVAL);
        assert_eq!(
            load_local_account_state(dir.path()).status,
            AccountAuthStatus::SignedIn
        );

        // 6. Partial failure (completed: false) preserves local account state and reports failed step.
        let (partial_pen, _) = MockPen::new(|req| {
            assert_eq!(req["op"], "account.delete");
            assert_eq!(req["deleteAccount"]["confirm"], true);
            assert_eq!(req["deleteAccount"]["confirmPhrase"], "DELETE ACCOUNT");
            Ok(json!({
                "accountId": "acct-1",
                "completed": false,
                "steps": [
                    {"step": "freeze_admissions", "status": "ok"},
                    {"step": "delete_remote_account", "status": "failed", "detail": "upstream 503"}
                ]
            }))
        });
        let partial = execute_with_transport(
            dir.path(),
            &ConnectCommand::Logout {
                delete_account: true,
                confirm_delete: true,
            },
            &partial_pen,
        )
        .await;
        match partial {
            CliOutcome::Error { code, message } => {
                assert_eq!(code, "account_delete_incomplete");
                assert!(
                    message.contains("delete_remote_account=failed"),
                    "{message}"
                );
                assert!(message.contains("upstream 503"), "{message}");
            }
            other => panic!("expected account_delete_incomplete, got {other:?}"),
        }
        assert!(
            account_state_path(dir.path()).exists(),
            "local state must be preserved on partial delete failure"
        );
        assert_eq!(
            load_local_account_state(dir.path()).status,
            AccountAuthStatus::SignedIn
        );

        // 7. Delete account WITH --confirm-delete completing cleanly (completed: true) clears local state.
        let (delete_pen, _) = MockPen::new(|req| {
            assert_eq!(req["op"], "account.delete");
            assert_eq!(req["deleteAccount"]["confirm"], true);
            assert_eq!(req["deleteAccount"]["confirmPhrase"], "DELETE ACCOUNT");
            Ok(json!({
                "accountId": "acct-1",
                "completed": true,
                "steps": [
                    {"step": "freeze_admissions", "status": "ok"},
                    {"step": "disconnect_account_uplinks", "status": "ok"}
                ]
            }))
        });
        let deleted = execute_with_transport(
            dir.path(),
            &ConnectCommand::Logout {
                delete_account: true,
                confirm_delete: true,
            },
            &delete_pen,
        )
        .await;
        let CliOutcome::Applied(val) = deleted else {
            panic!("expected Applied, got {deleted:?}");
        };
        let action: ConnectActionResult = serde_json::from_value(val).unwrap();
        assert_eq!(action.action, "delete-account");
        assert_eq!(action.account.unwrap().status, AccountAuthStatus::Anonymous);
        assert!(!account_state_path(dir.path()).exists());
    }

    #[test]
    fn timeout_for_op_returns_expected_durations() {
        assert_eq!(timeout_for_op("status"), Duration::from_secs(5));
        assert_eq!(timeout_for_op("ls"), Duration::from_secs(5));
        assert_eq!(timeout_for_op("account.status"), Duration::from_secs(5));
        assert_eq!(timeout_for_op("invite"), Duration::from_secs(10));
        for op in [
            "join",
            "leave",
            "revoke",
            "account-unbind",
            "account.login",
            "account.logout",
            "account.delete",
        ] {
            assert_eq!(timeout_for_op(op), Duration::from_secs(60), "op={op}");
        }
        assert_eq!(
            timeout_for_op("account.login.complete"),
            Duration::from_secs(600)
        );
        assert_eq!(
            timeout_for_request(&json!({"op": "account.login.complete"})),
            Duration::from_secs(600)
        );
        assert_eq!(
            timeout_for_request(&json!({"op": "account.login", "wait": true})),
            Duration::from_secs(600)
        );
        assert_eq!(
            timeout_for_request(&json!({"op": "account.login", "wait": false})),
            Duration::from_secs(60)
        );
        assert_eq!(
            timeout_for_request(&json!({"op": "account.login"})),
            Duration::from_secs(60)
        );
    }

    #[cfg(unix)]
    #[test]
    fn save_local_account_state_creates_owner_only_0600_file() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = tempfile::tempdir().unwrap();
        let state = AccountState {
            status: AccountAuthStatus::SignedIn,
            account_id: Some("acct-perm-1".into()),
            ..AccountState::anonymous()
        };
        save_local_account_state(dir.path(), &state).unwrap();
        let path = account_state_path(dir.path());
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "expected 0600 permissions, got {:o}", mode);
    }

    #[test]
    fn phone_revoke_uses_remove_phones_frame() {
        let frame = phone_revoke_frame("request-1", "aaaaaaaaaaaaaaaaaaaaaaaaaa");
        let value = serde_json::to_value(frame).unwrap();
        assert_eq!(value["type"], "remove_phones");
        assert_eq!(value["reqId"], "request-1");
        assert_eq!(value["phoneIds"], json!(["aaaaaaaaaaaaaaaaaaaaaaaaaa"]));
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
                compromised: false,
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
                compromised: false,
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

    #[tokio::test]
    async fn login_two_step_wait_no_wait_unsupported_op_and_device_code_scrubbing() {
        let dir = tempfile::tempdir().unwrap();

        // 1. --no-wait (wait: false) only calls step 1 (account.login with wait: false).
        let (no_wait_pen, no_wait_seen) = MockPen::new(|req| {
            assert_eq!(req["op"], "account.login");
            assert_eq!(req["wait"], false);
            Ok(json!({
                "verificationUri": "https://accounts.example.com/device",
                "userCode": "WAIT-1234",
                "deviceCode": "SECRET_DEVICE_CODE_NOWAIT_111",
                "interval": 5,
                "expiresIn": 600,
                "account": { "status": "signedOut" }
            }))
        });
        let non_blocking = execute_with_transport(
            dir.path(),
            &ConnectCommand::Login {
                provider: AccountProvider::Google,
                login_url: Some("https://accounts.example.com".into()),
                wait: false,
            },
            &no_wait_pen,
        )
        .await;
        let CliOutcome::Applied(nw_val) = non_blocking else {
            panic!("expected Applied, got {non_blocking:?}");
        };
        assert!(!nw_val.to_string().contains("SECRET_DEVICE_CODE_NOWAIT_111"));
        let nw_start: ConnectLoginStart = serde_json::from_value(nw_val).unwrap();
        assert_eq!(nw_start.user_code.as_deref(), Some("WAIT-1234"));
        assert_eq!(nw_start.account.status, AccountAuthStatus::Anonymous);
        {
            let calls = no_wait_seen.lock().unwrap();
            assert_eq!(calls.len(), 1);
            assert_eq!(calls[0]["op"], "account.login");
            assert_eq!(calls[0]["wait"], false);
        }

        // 2. UnsupportedOp on step 2 (account.login.complete) returns a clear actionable error.
        let (old_pen, old_seen) = MockPen::new(|req| match req["op"].as_str() {
            Some("account.login") => Ok(json!({
                "verificationUri": "https://accounts.example.com/device",
                "userCode": "OLD-5678",
                "deviceCode": "SECRET_DEVICE_CODE_OLD_222",
                "interval": 5,
                "expiresIn": 300,
                "account": { "status": "signedOut" }
            })),
            Some("account.login.complete") => {
                Err(PenControlError::UnsupportedOp("unknown op".into()))
            }
            other => panic!("unexpected op {other:?}"),
        });
        let unsupported = execute_with_transport(
            dir.path(),
            &ConnectCommand::Login {
                provider: AccountProvider::Google,
                login_url: Some("https://accounts.example.com".into()),
                wait: true,
            },
            &old_pen,
        )
        .await;
        match unsupported {
            CliOutcome::Error { code, message } => {
                assert_eq!(code, "unsupported_daemon_op");
                assert!(message.contains("account.login.complete"), "{message}");
                assert!(message.contains("--no-wait"), "{message}");
                assert!(!message.contains("SECRET_DEVICE_CODE_OLD_222"));
            }
            other => panic!("expected unsupported_daemon_op, got {other:?}"),
        }
        assert_eq!(old_seen.lock().unwrap().len(), 2);

        // 3. Step 2 failure echoing deviceCode must be scrubbed so deviceCode is never leaked.
        let (leak_pen, _) = MockPen::new(|req| match req["op"].as_str() {
            Some("account.login") => Ok(json!({
                "verificationUri": "https://accounts.example.com/device",
                "userCode": "ERR-9999",
                "deviceCode": "SECRET_DEVICE_CODE_LEAK_333",
                "account": { "status": "signedOut" }
            })),
            Some("account.login.complete") => Err(PenControlError::Refused(format!(
                "expired device code {}",
                req["deviceCode"].as_str().unwrap_or_default()
            ))),
            other => panic!("unexpected op {other:?}"),
        });
        let leaked = execute_with_transport(
            dir.path(),
            &ConnectCommand::Login {
                provider: AccountProvider::Google,
                login_url: Some("https://accounts.example.com".into()),
                wait: true,
            },
            &leak_pen,
        )
        .await;
        match leaked {
            CliOutcome::Error { code, message } => {
                assert_eq!(code, "pen_refused");
                assert!(
                    !message.contains("SECRET_DEVICE_CODE_LEAK_333"),
                    "deviceCode leaked in error: {message}"
                );
            }
            other => panic!("expected pen_refused, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn revoke_compromised_resolves_revoked_member_passes_flag_and_warns_within_512_chars() {
        let dir = tempfile::tempdir().unwrap();
        let (pen, seen) = MockPen::new(|req| match req["op"].as_str() {
            Some("ls") => Ok(json!({
                "self": "aaaaaaaaaaaaaaaaaaaaaaaaaa",
                "meshId": "mesh-abc",
                "members": [
                    {"nodeId": "aaaaaaaaaaaaaaaaaaaaaaaaaa", "signPub": "self-pub", "self": true}
                ],
                "revoked": [
                    {"nodeId": "cccccccccccccccccccccccccc", "signPub": "departed-pub"}
                ]
            })),
            Some("revoke") => {
                assert_eq!(req["subject"], "departed-pub");
                assert_eq!(req["compromised"], true);
                Ok(json!({
                    "results": [],
                    "message": "Revoked departed node and cascaded admissions."
                }))
            }
            other => panic!("unexpected op {other:?}"),
        });

        let out = execute_with_transport(
            dir.path(),
            &ConnectCommand::Revoke {
                target_id: "cccccccccccccccccccccccccc".into(),
                compromised: true,
            },
            &pen,
        )
        .await;
        let CliOutcome::Applied(val) = out else {
            panic!("expected Applied, got {out:?}");
        };
        let rev: ConnectRevokeResult = serde_json::from_value(val).unwrap();
        assert_eq!(rev.target_id, "cccccccccccccccccccccccccc");
        assert!(rev.revoked);
        assert!(rev.message.chars().count() <= 512);
        assert!(rev.message.contains("ACTION REQUIRED"));
        assert!(rev.message.contains("Rotate SSH keys"));
        assert!(rev.message.contains("webhook signing secrets"));
        assert!(rev.message.contains("guest share links"));
        assert!(
            seen.lock()
                .unwrap()
                .iter()
                .any(|r| r["op"] == "revoke" && r["compromised"] == true)
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn invite_phone_round_trips_create_phone_invite_over_verified_host_ws() {
        use std::os::unix::fs::PermissionsExt as _;

        use axum::extract::ws::Message as AxumWsMsg;
        use axum::{Router, extract::WebSocketUpgrade, http::HeaderMap, routing::get};
        use goat2_contracts::{ClientFrame, CommandValue, HostFrame, PhoneInvite};

        let dir = tempfile::tempdir().unwrap();
        let data = std::fs::canonicalize(dir.path()).unwrap();
        let data_str = data.display().to_string();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let expected_token = "host-phone-invite-test-token";
        let record = crate::server::HostJson {
            pid: std::process::id(),
            port,
            instance: "inst-phone-inv".into(),
            version: "0.2.0".into(),
            token: Some(expected_token.into()),
            data_dir: data_str.clone(),
            ..Default::default()
        };
        let host_json_path = data.join("host.json");
        std::fs::write(&host_json_path, serde_json::to_vec(&record).unwrap()).unwrap();
        std::fs::set_permissions(&host_json_path, std::fs::Permissions::from_mode(0o600)).unwrap();

        let health_dir = data_str.clone();
        let app = Router::new()
            .route(
                "/health",
                get(move || {
                    let health_dir = health_dir.clone();
                    async move {
                        axum::Json(json!({
                            "pid": std::process::id(),
                            "instance": "inst-phone-inv",
                            "dataDir": health_dir
                        }))
                    }
                }),
            )
            .route(
                "/ws",
                get(move |headers: HeaderMap, ws: WebSocketUpgrade| async move {
                    let auth = headers
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("");
                    assert_eq!(auth, format!("Bearer {expected_token}"));
                    ws.on_upgrade(|mut socket| async move {
                        if let Some(Ok(AxumWsMsg::Text(text))) = socket.recv().await {
                            let frame: ClientFrame = serde_json::from_str(&text).unwrap();
                            let ClientFrame::CreatePhoneInvite { req_id, .. } = frame else {
                                panic!("expected CreatePhoneInvite, got {frame:?}");
                            };
                            let reply = HostFrame::CommandResult {
                                req_id,
                                ok: true,
                                value: Some(CommandValue {
                                    phone_invite: Some(PhoneInvite {
                                        invite_id: "_AbCdEfGhIjKlMnO".into(),
                                        qr: "goat://pair?p=v1_test_phone_qr_payload".into(),
                                        expires_at: "2026-12-02T13:10:00Z".into(),
                                    }),
                                    ..Default::default()
                                }),
                                error: None,
                            };
                            let _ = socket
                                .send(AxumWsMsg::Text(
                                    serde_json::to_string(&reply).unwrap().into(),
                                ))
                                .await;
                        }
                    })
                }),
            );

        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let outcome = execute(
            &data,
            &ConnectCommand::Invite {
                ttl_secs: DEFAULT_INVITE_TTL_SECS,
                phone: true,
            },
        )
        .await;
        server.abort();

        let CliOutcome::Applied(val) = outcome else {
            panic!("expected Applied, got {outcome:?}");
        };
        assert_eq!(val["inviteId"], "_AbCdEfGhIjKlMnO");
        assert_eq!(val["kind"], "phone");
        assert_eq!(val["qr"], "goat://pair?p=v1_test_phone_qr_payload");
        assert_eq!(val["expiresAt"], "2026-12-02T13:10:00Z");
        assert_eq!(val["status"], "active");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn revoke_phone_dispatches_remove_phones_over_verified_host_ws() {
        use std::os::unix::fs::PermissionsExt as _;

        use axum::extract::ws::Message as AxumWsMsg;
        use axum::{Router, extract::WebSocketUpgrade, http::HeaderMap, routing::get};
        use goat2_contracts::{ClientFrame, HostFrame};

        let dir = tempfile::tempdir().unwrap();
        let data = std::fs::canonicalize(dir.path()).unwrap();
        let data_str = data.display().to_string();
        std::fs::create_dir_all(data.join("mesh")).unwrap();
        std::fs::write(
            data.join("mesh/phones.json"),
            serde_json::to_vec(&json!({"phones": [{"id": "aaaaaaaaaaaaaaaaaaaaaaaaaa"}]})).unwrap(),
        )
        .unwrap();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let expected_token = "host-phone-invite-test-token";
        let record = crate::server::HostJson {
            pid: std::process::id(),
            port,
            instance: "inst-phone-inv".into(),
            version: "0.2.0".into(),
            token: Some(expected_token.into()),
            data_dir: data_str.clone(),
            ..Default::default()
        };
        let host_json_path = data.join("host.json");
        std::fs::write(&host_json_path, serde_json::to_vec(&record).unwrap()).unwrap();
        std::fs::set_permissions(&host_json_path, std::fs::Permissions::from_mode(0o600)).unwrap();

        let health_dir = data_str.clone();
        let app = Router::new()
            .route(
                "/health",
                get(move || {
                    let health_dir = health_dir.clone();
                    async move {
                        axum::Json(json!({
                            "pid": std::process::id(),
                            "instance": "inst-phone-inv",
                            "dataDir": health_dir
                        }))
                    }
                }),
            )
            .route(
                "/ws",
                get(move |headers: HeaderMap, ws: WebSocketUpgrade| async move {
                    let auth = headers
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("");
                    assert_eq!(auth, format!("Bearer {expected_token}"));
                    ws.on_upgrade(|mut socket| async move {
                        if let Some(Ok(AxumWsMsg::Text(text))) = socket.recv().await {
                            let frame: ClientFrame = serde_json::from_str(&text).unwrap();
                            let ClientFrame::RemovePhones {
                                req_id, phone_ids, ..
                            } = frame
                            else {
                                panic!("expected RemovePhones, got {frame:?}");
                            };
                            assert_eq!(phone_ids, vec!["aaaaaaaaaaaaaaaaaaaaaaaaaa"]);
                            let reply = HostFrame::CommandResult {
                                req_id,
                                ok: true,
                                value: None,
                                error: None,
                            };
                            let _ = socket
                                .send(AxumWsMsg::Text(
                                    serde_json::to_string(&reply).unwrap().into(),
                                ))
                                .await;
                        }
                    })
                }),
            );

        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let (pen, seen) = MockPen::new(|_| Ok(json!({"members": []})));
        let outcome = execute_with_transport(
            &data,
            &ConnectCommand::Revoke {
                target_id: "aaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
                compromised: false,
            },
            &pen,
        )
        .await;
        server.abort();

        let CliOutcome::Applied(val) = outcome else {
            panic!("expected Applied, got {outcome:?}");
        };
        assert_eq!(val["targetKind"], "device");
        assert_eq!(val["revoked"], true);
        assert!(!seen.lock().unwrap().iter().any(|r| r["op"] == "revoke"));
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
            for expected_op in ["ls", "account.status"] {
                let (stream, _) = listener.accept().await.unwrap();
                let mut reader = BufReader::new(stream);
                let mut line = String::new();
                reader.read_line(&mut line).await.unwrap();
                let req: Value = serde_json::from_str(&line).unwrap();
                assert_eq!(req["op"], expected_op);
                let reply = if expected_op == "ls" {
                    json!({
                        "self": "aaaaaaaaaaaaaaaaaaaaaaaaaa",
                        "meshId": "mmmmmmmmmmmmmmmmmmmmmmmmmm",
                        "relay": "",
                        "uplink": "down",
                        "members": [{"nodeId": "aaaaaaaaaaaaaaaaaaaaaaaaaa", "self": true}]
                    })
                } else {
                    json!({
                        "bound": false,
                        "deleting": false,
                        "uplink": "down"
                    })
                };
                reader
                    .get_mut()
                    .write_all(format!("{reply}\n").as_bytes())
                    .await
                    .unwrap();
            }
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

    #[cfg(unix)]
    #[tokio::test]
    async fn unix_pen_control_transport_preserves_partial_delete_step_report_with_error() {
        use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

        let dir = tempfile::Builder::new()
            .prefix("p10del")
            .tempdir_in("/tmp")
            .unwrap();
        let data = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::create_dir_all(data.join("pen")).unwrap();
        std::fs::write(data.join("pen/channel"), "release\n").unwrap();
        let state = AccountState {
            status: AccountAuthStatus::SignedIn,
            account_id: Some("acct_partial_1".into()),
            anonymous_mode: false,
            ..AccountState::anonymous()
        };
        save_local_account_state(&data, &state).unwrap();

        let listener = tokio::net::UnixListener::bind(data.join("pen/control.sock")).unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            let req: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(req["op"], "account.delete");
            assert_eq!(req["deleteAccount"]["confirm"], true);
            assert_eq!(req["deleteAccount"]["confirmPhrase"], "DELETE ACCOUNT");
            let reply = json!({
                "accountId": "acct_partial_1",
                "completed": false,
                "deleted": false,
                "error": "delete_remote_account: upstream 503",
                "steps": [
                    {"step": "freeze_admissions", "status": "ok"},
                    {"step": "delete_remote_account", "status": "failed", "detail": "upstream 503"}
                ]
            });
            reader
                .get_mut()
                .write_all(format!("{reply}\n").as_bytes())
                .await
                .unwrap();
        });

        let outcome = execute(
            &data,
            &ConnectCommand::Logout {
                delete_account: true,
                confirm_delete: true,
            },
        )
        .await;
        server.await.unwrap();

        match outcome {
            CliOutcome::Error { code, message } => {
                assert_eq!(code, "account_delete_incomplete");
                assert!(message.contains("delete_remote_account"), "{message}");
                assert!(message.contains("upstream 503"), "{message}");
            }
            other => panic!("expected account_delete_incomplete, got {other:?}"),
        }
        assert!(
            account_state_path(&data).exists(),
            "local account state must stay intact on partial delete failure"
        );
    }

    #[tokio::test]
    async fn parse_relay_mode_maps_go_pen_daemon_strings_and_logout_reports_truthfully() {
        assert_eq!(
            parse_relay_mode(&json!("relay-active")),
            Some(ConnectRelayMode::DirectAndRelay)
        );
        assert_eq!(
            parse_relay_mode(&json!("zero-relay-anonymous")),
            Some(ConnectRelayMode::DisabledAnonymous)
        );

        let dir = tempfile::tempdir().unwrap();
        let (transport, _calls) = MockPen::new(|req| {
            assert_eq!(req["op"], "account.logout");
            Ok(json!({
                "signedOut": true,
                "meshBound": false,
                "relayMode": "relay-active"
            }))
        });
        let outcome = execute_with_transport(
            dir.path(),
            &ConnectCommand::Logout {
                delete_account: false,
                confirm_delete: false,
            },
            &transport,
        )
        .await;
        let CliOutcome::Applied(val) = outcome else {
            panic!("expected Applied, got {outcome:?}");
        };
        let msg = val["message"].as_str().unwrap();
        assert!(!msg.contains("anonymous direct-only"), "{msg}");
        assert!(msg.contains("directAndRelay"), "{msg}");
    }

    #[tokio::test]
    async fn execute_redeem_validates_and_maps_daemon_reply() {
        let dir = tempfile::tempdir().unwrap();

        // Invalid format rejected before hitting transport.
        let (unused, calls) = MockPen::new(|_| unreachable!("transport must not be called"));
        let bad = execute_with_transport(
            dir.path(),
            &ConnectCommand::Redeem {
                code: "NOT-VALID".into(),
                login_url: None,
            },
            &unused,
        )
        .await;
        assert!(
            matches!(bad, CliOutcome::Error { ref code, .. } if code == "invalid_early_access_code")
        );
        assert!(calls.lock().unwrap().is_empty());

        // Valid lowercase code is normalized and sent to account.early_access.redeem (Free tier).
        let (pen, calls) = MockPen::new(|req| {
            assert_eq!(req["op"], "account.early_access.redeem");
            assert_eq!(req["code"], "GOAT-AB12-CD34");
            assert_eq!(req["loginUrl"], "https://auth.trygoat.ai");
            Ok(json!({
                "status": "early_access",
                "relayAllowed": true,
                "tier": "free",
                "maxHosts": 3,
                "maxPhones": 2,
                "allowProxy": false,
                "capBytes": 200u64 << 30,
                "redeemedAt": 1_796_558_400_000i64
            }))
        });
        let ok = execute_with_transport(
            dir.path(),
            &ConnectCommand::Redeem {
                code: "goat-ab12-cd34".into(),
                login_url: Some("https://auth.trygoat.ai".into()),
            },
            &pen,
        )
        .await;
        let CliOutcome::Applied(val) = ok else {
            panic!("expected Applied, got {ok:?}");
        };
        assert_eq!(calls.lock().unwrap().len(), 1);
        assert_eq!(val["status"], "earlyAccess");
        assert_eq!(val["relayAllowed"], true);
        assert_eq!(val["tier"], "free");
        assert_eq!(val["maxHosts"], 3);
        assert_eq!(val["maxPhones"], 2);
        assert_eq!(val["allowProxy"], false);
        assert_eq!(val["monthlyCapBytes"], 200u64 << 30);
        let msg = val["message"].as_str().unwrap();
        assert!(msg.contains("up to 3 hosts, 2 phones"), "{msg}");
        assert!(msg.contains("200 GiB/mo"), "{msg}");

        // Ultra tier code unlocks 100 hosts, unlimited phones, unlimited relay, and no proxy.
        // Also verifies canonical goat-cloud payload without a "status" field (redeemed: true).
        let (pen_ultra, _) = MockPen::new(|req| {
            assert_eq!(req["code"], "GOAT-ULTR-9999");
            Ok(json!({
                "redeemed": true,
                "relayAllowed": true,
                "tier": "ultra",
                "maxHosts": 100,
                "allowProxy": false,
                "redeemedAt": 1_796_558_400_000i64
            }))
        });
        let ultra = execute_with_transport(
            dir.path(),
            &ConnectCommand::Redeem {
                code: "GOAT-ULTR-9999".into(),
                login_url: None,
            },
            &pen_ultra,
        )
        .await;
        let CliOutcome::Applied(uval) = ultra else {
            panic!("expected Applied, got {ultra:?}");
        };
        assert_eq!(uval["tier"], "ultra");
        assert_eq!(uval["maxHosts"], 100);
        assert_eq!(uval["allowProxy"], false);
        assert!(uval.get("maxPhones").is_none());
        assert!(uval.get("monthlyCapBytes").is_none());
        let umsg = uval["message"].as_str().unwrap();
        assert!(umsg.contains("up to 100 hosts, unlimited phones"), "{umsg}");
        assert!(umsg.contains("unlimited relay"), "{umsg}");
        assert!(!umsg.contains("proxy unlocked"), "{umsg}");
    }
}
