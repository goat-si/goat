//! The control socket's one-shot ops, each on its own connection: the relay byte counts of `ls`, `traffic.report`,
//! `direct.set` and `join.code.relay` (moved out of control.rs unchanged; control.rs re-exports them).

use super::*;

/// Counted DATA bytes over relay paths in the local Pen node's rolling window, by current peer.
/// Pen's counters are in-memory, bucketed and best effort; a missing capability or invalid reading is an error.
pub async fn relay_bytes_24h(
    node: &PenNode,
) -> Result<std::collections::BTreeMap<String, u64>, ControlError> {
    tokio::time::timeout(Duration::from_secs(5), async {
        let stream = connect(node).await?;
        relay_bytes_on(stream).await
    })
    .await
    .map_err(|_| ControlError::Timeout)?
}

pub(super) async fn relay_bytes_on<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(
    stream: S,
) -> Result<std::collections::BTreeMap<String, u64>, ControlError> {
    use tokio::io::AsyncReadExt as _;
    const CAP: u64 = 4 * 1024 * 1024;
    const MAX: u64 = (1 << 53) - 1;
    let bad = || ControlError::Unexpected("invalid traffic reading");
    let mut reader = BufReader::new(stream);
    reader.get_mut().write_all(b"{\"op\":\"ls\"}\n").await?;
    let mut line = Vec::new();
    reader.take(CAP + 1).read_until(b'\n', &mut line).await?;
    if line.len() as u64 > CAP || line.last() != Some(&b'\n') {
        return Err(bad());
    }
    let value: serde_json::Value = serde_json::from_slice(&line).map_err(|_| bad())?;
    if value.get("trafficReading").and_then(|v| v.as_u64()) != Some(1) {
        return Err(ControlError::Unsupported);
    }
    let members = value
        .get("members")
        .and_then(|v| v.as_array())
        .ok_or_else(bad)?;
    let mut result = std::collections::BTreeMap::new();
    let mut seen = std::collections::BTreeSet::new();
    for member in members {
        let id = member
            .get("nodeId")
            .and_then(|v| v.as_str())
            .filter(|id| is_client_id(id))
            .ok_or_else(bad)?;
        if !seen.insert(id) {
            return Err(bad());
        }
        let is_self = member
            .get("self")
            .and_then(|v| v.as_bool())
            .ok_or_else(bad)?;
        let mut total = 0u64;
        if let Some(traffic) = member.get("traffic24h") {
            let member_count = |name| {
                traffic
                    .get(name)
                    .and_then(|v| v.as_u64())
                    .filter(|n| *n <= MAX)
                    .ok_or_else(bad)
            };
            let expected_in = member_count("in")?;
            let expected_out = member_count("out")?;
            let (mut sum_in, mut sum_out) = (0u64, 0u64);
            let mut paths = std::collections::BTreeSet::new();
            let relays = traffic
                .get("relays")
                .and_then(|v| v.as_array())
                .ok_or_else(bad)?;
            for relay in relays {
                let path = relay.get("url").and_then(|v| v.as_str()).ok_or_else(bad)?;
                if !paths.insert(path) {
                    return Err(bad());
                }
                let count = |name| {
                    relay
                        .get(name)
                        .and_then(|v| v.as_u64())
                        .filter(|n| *n <= MAX)
                        .ok_or_else(bad)
                };
                let incoming = count("in")?;
                let outgoing = count("out")?;
                sum_in = sum_in
                    .checked_add(incoming)
                    .filter(|n| *n <= MAX)
                    .ok_or_else(bad)?;
                sum_out = sum_out
                    .checked_add(outgoing)
                    .filter(|n| *n <= MAX)
                    .ok_or_else(bad)?;
                if path != "direct" {
                    total = total
                        .checked_add(incoming)
                        .and_then(|v| v.checked_add(outgoing))
                        .filter(|v| *v <= MAX)
                        .ok_or_else(bad)?;
                }
            }
            if sum_in != expected_in || sum_out != expected_out {
                return Err(bad());
            }
        }
        if !is_self {
            result.insert(id.to_owned(), total);
        }
    }
    Ok(result)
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
    .map_err(|e| ReportError::NotCounted(ControlError::Io(std::io::Error::other(e))))?;
    req.push(b'\n');
    match tokio::time::timeout_at(deadline, r.get_mut().write_all(&req)).await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => return Err(ReportError::NotCounted(ControlError::Io(e))),
        Err(_) => return Err(ReportError::NotCounted(ControlError::Timeout)),
    }
    match tokio::time::timeout_at(deadline, read_answer(&mut r)).await {
        Ok(Ok(Some(v))) if v.get("t").and_then(|t| t.as_str()) == Some("counted") => Ok(()),
        Ok(Err(ControlError::Refused(e))) => Err(ReportError::NotCounted(ControlError::Refused(e))),
        // a Rust daemon's refusal of an unverified client comes before it counts anything
        Ok(Err(ControlError::ImplRefused)) => {
            Err(ReportError::NotCounted(ControlError::ImplRefused))
        }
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

/// Deadline of one direct.set: the listener's close waits for its live direct sessions to end.
const DIRECT_SET_DEADLINE: Duration = Duration::from_secs(15);

/// What op direct.set answered: the listener's state ("off", "failed" or its first address),
/// any bind/tailnet error detail Pen reported, and the mode in force (None from a node older than v1.16).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectSetAnswer {
    pub direct: String,
    pub direct_error: Option<String>,
    pub mode: Option<goat2_contracts::DirectMode>,
}

/// Op direct.set (CONTRACT "Direct listener", switch v1.12, modes v1.16): puts the node's direct listeners in mode
/// (off, tailnet or lan) and answers their state. The line carries the v1.12 "lan" beside "mode" (true only for lan),
/// so a node older than v1.16, which ignores "mode", goes relay only for tailnet and never opens a wildcard listener
/// it was not asked for. A node older than v1.12 refuses the op as unknown.
pub async fn set_direct(
    node: &PenNode,
    mode: goat2_contracts::DirectMode,
) -> Result<DirectSetAnswer, ControlError> {
    let deadline = Instant::now() + DIRECT_SET_DEADLINE;
    let stream = tokio::time::timeout_at(deadline, connect(node))
        .await
        .map_err(|_| ControlError::Timeout)??;
    set_direct_on(stream, mode, deadline).await
}

pub(crate) async fn set_direct_on<S>(
    stream: S,
    mode: goat2_contracts::DirectMode,
    deadline: Instant,
) -> Result<DirectSetAnswer, ControlError>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let mut r = BufReader::new(stream);
    let lan = mode == goat2_contracts::DirectMode::Lan;
    let mut req = serde_json::to_vec(
        &serde_json::json!({"op": "direct.set", "mode": mode.as_str(), "lan": lan}),
    )
    .map_err(|e| ControlError::Io(std::io::Error::other(e)))?;
    req.push(b'\n');
    tokio::time::timeout_at(deadline, r.get_mut().write_all(&req))
        .await
        .map_err(|_| ControlError::Timeout)?
        .map_err(ControlError::Io)?;
    match tokio::time::timeout_at(deadline, read_answer(&mut r)).await {
        Ok(Ok(Some(v))) => {
            let direct =
                v.get("direct")
                    .and_then(|d| d.as_str())
                    .ok_or(ControlError::Unexpected(
                        "a direct.set answer without direct",
                    ))?;
            let direct_error = v
                .get("directError")
                .and_then(|e| e.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let mode = v
                .get("directMode")
                .and_then(|m| m.as_str())
                .and_then(goat2_contracts::DirectMode::parse);
            Ok(DirectSetAnswer {
                direct: direct.to_owned(),
                direct_error,
                mode,
            })
        }
        Ok(Ok(None)) => Err(ControlError::Unexpected("closed before answering")),
        Ok(Err(e)) => Err(e),
        Err(_) => Err(ControlError::Timeout),
    }
}

/// Deadline of one join.code.relay: Pen waits up to 5 s for a new rendezvous's first uplink.
const CODE_JOIN_RELAY_DEADLINE: Duration = Duration::from_secs(12);

/// Op join.code.relay (CONTRACT "Code join", through a relay, v1.17): opens or renews this node's code join rendezvous
/// for label, or closes it with None. Answers whether it is open and whether one of its uplinks was up. A node older
/// than v1.17 refuses the op as unknown.
pub async fn set_code_join_relay(
    node: &PenNode,
    label: Option<&str>,
) -> Result<(bool, bool), ControlError> {
    let deadline = Instant::now() + CODE_JOIN_RELAY_DEADLINE;
    let stream = tokio::time::timeout_at(deadline, connect(node))
        .await
        .map_err(|_| ControlError::Timeout)??;
    set_code_join_relay_on(stream, label, deadline).await
}

pub(crate) async fn set_code_join_relay_on<S>(
    stream: S,
    label: Option<&str>,
    deadline: Instant,
) -> Result<(bool, bool), ControlError>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let mut r = BufReader::new(stream);
    let mut req = serde_json::to_vec(
        &serde_json::json!({"op": "join.code.relay", "label": label.unwrap_or("")}),
    )
    .map_err(|e| ControlError::Io(std::io::Error::other(e)))?;
    req.push(b'\n');
    tokio::time::timeout_at(deadline, r.get_mut().write_all(&req))
        .await
        .map_err(|_| ControlError::Timeout)?
        .map_err(ControlError::Io)?;
    match tokio::time::timeout_at(deadline, read_answer(&mut r)).await {
        Ok(Ok(Some(v))) if v.get("t").and_then(|t| t.as_str()) == Some("code-join-relay") => Ok((
            v.get("open").and_then(|o| o.as_bool()).unwrap_or(false),
            v.get("up").and_then(|o| o.as_bool()).unwrap_or(false),
        )),
        Ok(Ok(Some(_))) => Err(ControlError::Unexpected(
            "a join.code.relay answer of another type",
        )),
        Ok(Ok(None)) => Err(ControlError::Unexpected("closed before answering")),
        Ok(Err(e)) => Err(e),
        Err(_) => Err(ControlError::Timeout),
    }
}
