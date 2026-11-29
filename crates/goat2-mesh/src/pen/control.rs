//! The Pen 2 node's control socket: owner-only, one JSON request line, answer lines
//! (pen/internal/daemon/control.go; CONTRACT "Registration", "Traffic counters").
//!
//! New in GOAT 2 (v1 GOAT registered no service: docs/internals/pen.md:131-132 @ 916b5ccc1b2). The
//! register flow follows v1 Pen's own holder, `pen service register` (pen/internal/cli/svcregister.go),
//! and the report outcomes follow its reporter (pen/internal/cli/traffic.go).

use std::time::Duration;

use serde::Serialize;
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::sync::mpsc;
use tokio::time::Instant;

use super::home::{NodeError, PenNode};
use super::key::{ServiceKey, valid_service_name};

/// A control answer line is small; a longer one is a broken node.
const ANSWER_CAP: u64 = 64 * 1024;
/// CONTRACT "Traffic counters": connecting, writing and the answer within 1 s.
const REPORT_DEADLINE: Duration = Duration::from_secs(1);
/// Connecting and the register answer (Pen's own control calls use 2 s to connect, control.go dialTimeout).
const REGISTER_DEADLINE: Duration = Duration::from_secs(5);

/// Errors never carry the node's raw answer: a line that echoed a request could hold the key.
#[derive(Debug, thiserror::Error)]
pub enum ControlError {
    #[error(transparent)]
    Node(#[from] NodeError),
    #[error("no Pen 2 node answers at {0} (start it with its up command)")]
    NoNode(String),
    #[error("the Pen 2 control socket is not supported on this OS yet")]
    Unsupported,
    #[error("the node refused: {0}")]
    Refused(String),
    #[error("the node answered something unexpected: {0}")]
    Unexpected(&'static str),
    #[error("the node did not answer in time")]
    Timeout,
    #[error("invalid request: {0}")]
    Invalid(&'static str),
    #[error("control socket: {0}")]
    Io(#[from] std::io::Error),
}

#[cfg(unix)]
pub(crate) type ControlStream = tokio::net::UnixStream;

/// Connects to the node's control socket after checking the folder belongs to the node's channel.
/// Pen on Windows also listens on an AF_UNIX socket, which tokio does not offer there; until GOAT 2 runs
/// on Windows this says so instead of pretending.
#[cfg(unix)]
pub async fn connect(node: &PenNode) -> Result<ControlStream, ControlError> {
    node.check_channel()?;
    let p = node.socket_path();
    tokio::net::UnixStream::connect(&p)
        .await
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused => {
                ControlError::NoNode(p.display().to_string())
            }
            _ => ControlError::Io(e),
        })
}

#[cfg(not(unix))]
pub(crate) type ControlStream = tokio::io::DuplexStream;

#[cfg(not(unix))]
pub async fn connect(node: &PenNode) -> Result<ControlStream, ControlError> {
    node.check_channel()?;
    Err(ControlError::Unsupported)
}

async fn read_answer<R: tokio::io::AsyncBufRead + Unpin>(
    r: &mut R,
) -> Result<Option<serde_json::Value>, ControlError> {
    use tokio::io::AsyncReadExt as _;
    let mut line = Vec::new();
    let n = r.take(ANSWER_CAP + 1).read_until(b'\n', &mut line).await?;
    if n == 0 {
        return Ok(None);
    }
    if line.last() != Some(&b'\n') {
        return Err(ControlError::Unexpected(
            "an answer without LF or over 64 KiB",
        ));
    }
    let v: serde_json::Value = serde_json::from_slice(&line)
        .map_err(|_| ControlError::Unexpected("an answer that is not JSON"))?;
    if let Some(e) = v.get("error").and_then(|e| e.as_str()) {
        return Err(ControlError::Refused(e.to_owned()));
    }
    Ok(Some(v))
}

/// What happens to a held registration after it was answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegistrationEvent {
    /// A newer registration of the same name took it over (`{"t":"replaced","id":R}`).
    Replaced { id: String },
    /// The node closed the connection (it stopped, or a write to this holder failed).
    Closed,
    /// Any other line (v1.3 answers to ops on the registration), passed through.
    Line(serde_json::Value),
}

/// A service name held on the node. It lives exactly as long as this value: dropping it closes the
/// connection and the node removes registration `id` and nothing else (CONTRACT "Registration").
pub struct Registration {
    pub id: String,
    pub name: String,
    pub port: u16,
    pub events: mpsc::Receiver<RegistrationEvent>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Registration {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[derive(Serialize)]
struct RegisterRequest<'a> {
    op: &'static str,
    name: &'a str,
    port: u16,
    key: String,
}

/// Registers `name` for the loopback `port` with key K. Replaces any current holder of the name.
pub async fn register(
    node: &PenNode,
    name: &str,
    port: u16,
    key: &ServiceKey,
) -> Result<Registration, ControlError> {
    if !valid_service_name(name) {
        return Err(ControlError::Invalid("service name"));
    }
    if port == 0 {
        return Err(ControlError::Invalid("port"));
    }
    let stream = tokio::time::timeout(REGISTER_DEADLINE, connect(node))
        .await
        .map_err(|_| ControlError::Timeout)??;
    register_on(stream, name, port, key).await
}

pub(crate) async fn register_on<S>(
    stream: S,
    name: &str,
    port: u16,
    key: &ServiceKey,
) -> Result<Registration, ControlError>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let mut r = BufReader::new(stream);
    let mut req = serde_json::to_vec(&RegisterRequest {
        op: "service.register",
        name,
        port,
        key: key.text(),
    })
    .expect("plain struct serializes");
    req.push(b'\n');
    let answer = tokio::time::timeout(REGISTER_DEADLINE, async {
        r.get_mut().write_all(&req).await?;
        read_answer(&mut r).await
    })
    .await
    .map_err(|_| ControlError::Timeout)?
    // A refusal's text comes from the node; never let it carry the key (review of 255739cc871, finding 2).
    .map_err(|e| match e {
        ControlError::Refused(m) => ControlError::Refused(m.replace(&key.text(), "<key>")),
        e => e,
    })?
    .ok_or(ControlError::Unexpected("closed before answering"))?;
    let ok = answer.get("t").and_then(|t| t.as_str()) == Some("registered")
        && answer.get("name").and_then(|n| n.as_str()) == Some(name)
        && answer.get("port").and_then(|p| p.as_u64()) == Some(u64::from(port));
    let Some(id) = answer
        .get("id")
        .and_then(|i| i.as_str())
        .filter(|_| ok)
        .map(str::to_owned)
    else {
        return Err(ControlError::Unexpected(
            "not a registration of this name and port",
        ));
    };
    let (tx, events) = mpsc::channel(16);
    let task = tokio::spawn(async move {
        loop {
            let ev = match read_answer(&mut r).await {
                Ok(None) | Err(ControlError::Io(_)) => RegistrationEvent::Closed,
                Ok(Some(v)) if v.get("t").and_then(|t| t.as_str()) == Some("replaced") => {
                    RegistrationEvent::Replaced {
                        id: v
                            .get("id")
                            .and_then(|i| i.as_str())
                            .unwrap_or_default()
                            .to_owned(),
                    }
                }
                Ok(Some(v)) => RegistrationEvent::Line(v),
                Err(e) => RegistrationEvent::Line(serde_json::json!({ "error": e.to_string() })),
            };
            let end = matches!(
                ev,
                RegistrationEvent::Closed | RegistrationEvent::Replaced { .. }
            );
            if tx.send(ev).await.is_err() || end {
                return;
            }
        }
    });
    Ok(Registration {
        id,
        name: name.to_owned(),
        port,
        events,
        task,
    })
}

/// One `traffic.report`: the bytes of one session since its last settled report.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct TrafficReport {
    pub node: String,
    pub relay: String,
    #[serde(rename = "in")]
    pub bytes_in: u64,
    #[serde(rename = "out")]
    pub bytes_out: u64,
}

#[derive(Serialize)]
struct TrafficRequest<'a> {
    op: &'static str,
    #[serde(flatten)]
    report: &'a TrafficReport,
}

/// Why a report did not settle, and so what to do with its bytes (CONTRACT "Traffic counters";
/// pen/internal/cli/traffic.go keeps the first kind for a later report and drops the second).
#[derive(Debug, thiserror::Error)]
pub enum ReportError {
    /// The node certainly did not count it: the line never reached it whole, or it refused the report.
    /// Keep the bytes for a later report.
    #[error("not counted: {0}")]
    NotCounted(ControlError),
    /// The whole line was written but no proper answer came in time: it may have been counted, so its
    /// bytes are never sent again.
    #[error("maybe counted: {0}")]
    MaybeCounted(ControlError),
}

/// Sends one report within 1 s.
pub async fn report_traffic(node: &PenNode, report: &TrafficReport) -> Result<(), ReportError> {
    const MAX: u64 = (1 << 53) - 1;
    if report.bytes_in > MAX || report.bytes_out > MAX || report.relay.len() > 512 {
        return Err(ReportError::NotCounted(ControlError::Invalid(
            "traffic report out of range",
        )));
    }
    let deadline = Instant::now() + REPORT_DEADLINE;
    let stream = match tokio::time::timeout_at(deadline, connect(node)).await {
        Ok(Ok(s)) => s,
        Ok(Err(e)) => return Err(ReportError::NotCounted(e)),
        Err(_) => return Err(ReportError::NotCounted(ControlError::Timeout)),
    };
    report_on(stream, report, deadline).await
}

pub(crate) async fn report_on<S>(
    stream: S,
    report: &TrafficReport,
    deadline: Instant,
) -> Result<(), ReportError>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let mut r = BufReader::new(stream);
    let mut req = serde_json::to_vec(&TrafficRequest {
        op: "traffic.report",
        report,
    })
    .expect("plain struct serializes");
    req.push(b'\n');
    match tokio::time::timeout_at(deadline, r.get_mut().write_all(&req)).await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => return Err(ReportError::NotCounted(ControlError::Io(e))),
        Err(_) => return Err(ReportError::NotCounted(ControlError::Timeout)),
    }
    match tokio::time::timeout_at(deadline, read_answer(&mut r)).await {
        Ok(Ok(Some(v))) if v.get("t").and_then(|t| t.as_str()) == Some("counted") => Ok(()),
        Ok(Err(ControlError::Refused(e))) => Err(ReportError::NotCounted(ControlError::Refused(e))),
        Ok(Ok(Some(_))) => Err(ReportError::MaybeCounted(ControlError::Unexpected(
            "an answer other than counted",
        ))),
        Ok(Ok(None)) => Err(ReportError::MaybeCounted(ControlError::Unexpected(
            "closed before answering",
        ))),
        Ok(Err(e)) => Err(ReportError::MaybeCounted(e)),
        Err(_) => Err(ReportError::MaybeCounted(ControlError::Timeout)),
    }
}

#[cfg(test)]
#[path = "control_tests.rs"]
mod tests;
