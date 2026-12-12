//! The local Pen control socket: per-op request timeouts, the transport trait and its Unix socket
//! implementation, and the shared mapping of Pen errors and results to [`CliOutcome`].

use std::path::PathBuf;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::Value;

use crate::cli::CliOutcome;
use crate::cli::client::scrub_text;

const PEN_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

const PEN_READ_TIMEOUT: Duration = Duration::from_secs(5);

const PEN_INVITE_TIMEOUT: Duration = Duration::from_secs(10);

pub(crate) const PEN_MUTATION_TIMEOUT: Duration = Duration::from_secs(60);

const PEN_LOGIN_WAIT_TIMEOUT: Duration = Duration::from_secs(600);

const PEN_ANSWER_CAP: u64 = 256 * 1024;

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
        | "account.early_access.redeem"
        | "account.join.qr.refresh" => PEN_MUTATION_TIMEOUT,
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

pub(super) fn serialize_outcome<T: serde::Serialize>(value: &T) -> CliOutcome {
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

pub(super) fn map_pen_error(err: PenControlError, secrets: &[String]) -> CliOutcome {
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
