//! Joining with a six-digit code shown on both screens, without an account or a relay (PRD part10 identity.md J2 / J3 /
//! J4, index.md done condition 2; Pen contract v1.10 "Code join"; lane goat2_pen_connection_path_join slice 3).
//!
//! The new machine: `code_join_start` opens Pen's `join.code` op toward a tailnet address and answers the code Pen read
//! from the handshake; the Pen connection stays open in [CodeJoins] until `code_join_finish` sends `confirm` or
//! `cancel` and reads how it ended. The machine joined through: a watcher follows Pen's `join.code.watch` and
//! publishes the waiting machines in `host_status.codeJoins`; `code_join_answer` is Pen's `join.code.answer`.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use goat2_contracts::{
    CodeJoinAnswer, CodeJoinAnswerState, CodeJoinOutcome, CodeJoinRequest, CodeJoinResult,
    CodeJoinStarted, MAX_CODE_JOINS,
};
use goat2_fleet::naming::TailscaleRead;
use goat2_host_api::code_join_address::{CodeJoinRefusal, CodeJoinTarget, check_pen_supports};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};

/// From the request to the code: Pen reads the other machine's key (5 s), dials it and runs the handshake.
const START_TIMEOUT: Duration = Duration::from_secs(40);
/// From `confirm` to the end: the other machine's person has until the request's 10 minutes run out.
const FINISH_TIMEOUT: Duration = Duration::from_secs(11 * 60);
/// A started join nobody finished is dropped (and so cancelled) after this.
const ABANDONED_AFTER: Duration = Duration::from_secs(11 * 60);
const LINE_CAP: u64 = 256 * 1024;
const WATCH_RETRY: Duration = Duration::from_secs(5);

type Reader = BufReader<Box<dyn tokio::io::AsyncRead + Send + Unpin>>;
type Writer = Box<dyn tokio::io::AsyncWrite + Send + Unpin>;

struct Started {
    reader: Reader,
    writer: Writer,
    at: Instant,
}

/// Why a code join command could not run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodeJoinError {
    /// The request cannot work as asked (a person can change it): Pen's own words.
    Invalid(String),
    /// Pen is not running here, is too old, or the other machine did not answer.
    Unavailable(String),
    /// No started join with that id (finished, abandoned, or another host process).
    UnknownJoin,
    /// The host refused the address or this machine's Pen cannot take it (code_join_address).
    Refused(CodeJoinRefusal),
}

impl CodeJoinError {
    /// Converts this join error into a host WS `CommandError`.
    pub fn into_command_error(self) -> goat2_contracts::CommandError {
        use goat2_host_api::Reason;
        match self {
            Self::Invalid(m) => goat2_host_api::command_error(Reason::InvalidRequest, m),
            Self::Unavailable(m) => goat2_host_api::command_error(Reason::NotAvailable, m),
            Self::Refused(r) => r.command_error(),
            Self::UnknownJoin => goat2_host_api::command_error(
                Reason::InvalidRequest,
                "No code join with that id is waiting here (it ended or was abandoned).",
            ),
        }
    }
}

/// This host's code joins, both sides (and account-join approvals watching Pen's `pending.watch`).
#[derive(Default)]
pub struct CodeJoins {
    started: Mutex<HashMap<String, Started>>,
    /// Confirmed joins waiting on the other machine: a `code_join_finish` without confirm ends them.
    confirmed: Mutex<HashMap<String, tokio::sync::oneshot::Sender<()>>>,
    waiting: Mutex<Vec<CodeJoinRequest>>,
    watcher: OnceLock<()>,
    account_joins: Arc<crate::account_join::AccountJoins>,
}

fn pen_text(v: &Value) -> Option<String> {
    v.get("error")
        .and_then(Value::as_str)
        .map(|e| e.chars().take(300).collect())
}

async fn read_line(reader: &mut Reader, deadline: Duration) -> Result<Value, CodeJoinError> {
    let mut buf = Vec::new();
    let n = tokio::time::timeout(
        deadline,
        (&mut *reader).take(LINE_CAP).read_until(b'\n', &mut buf),
    )
    .await
    .map_err(|_| CodeJoinError::Unavailable("This machine's Pen did not answer in time.".into()))?
    .map_err(|_| CodeJoinError::Unavailable("This machine's Pen closed the connection.".into()))?;
    if n == 0 {
        return Err(CodeJoinError::Unavailable(
            "This machine's Pen closed the connection.".into(),
        ));
    }
    serde_json::from_slice(&buf).map_err(|_| {
        CodeJoinError::Unavailable("This machine's Pen gave an answer GOAT cannot read.".into())
    })
}

fn new_id() -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(rand::random::<[u8; 12]>())
}

/// What a final `join.code` line means for the new machine.
pub fn outcome_of(line: &Value) -> CodeJoinResult {
    if let Some(members) = line.get("members").and_then(Value::as_array) {
        return CodeJoinResult {
            outcome: CodeJoinOutcome::Joined,
            machines: Some(members.len() as u32),
            message: None,
        };
    }
    let text = pen_text(line).unwrap_or_else(|| "Pen ended the join without saying why.".into());
    let outcome = if text.starts_with("declined") {
        CodeJoinOutcome::Declined
    } else if text.starts_with("expired") {
        CodeJoinOutcome::Expired
    } else if text.starts_with("cancelled") {
        CodeJoinOutcome::Cancelled
    } else {
        CodeJoinOutcome::Failed
    };
    CodeJoinResult {
        outcome,
        machines: None,
        message: (outcome == CodeJoinOutcome::Failed).then_some(text),
    }
}

/// The code join rendezvous label (Pen contract v1.17 "Code join", through a relay; option C): the tailnet's MagicDNS
/// suffix and the joined machine's Tailscale IPv4, as "tail1234.ts.net/100.101.1.2". Both machines compute it from
/// their own `tailscale status`: the joined machine from its own name and address (own_rendezvous), the new machine
/// from its own name and the peer it picked (rendezvous_toward). None without a MagicDNS name: a Tailscale IPv4 alone
/// is reused across tailnets, so it never names a rendezvous by itself.
pub fn rendezvous_label(magic_dns: Option<&str>, ipv4: Ipv4Addr) -> Option<String> {
    let name = magic_dns?.trim().trim_end_matches('.').to_ascii_lowercase();
    // A ts.net tailnet's suffix is its last three labels, whatever dots the machine's own name holds; any other
    // MagicDNS name is the machine's first label and the suffix.
    let suffix = if name.ends_with(".ts.net") {
        let labels: Vec<&str> = name.split('.').collect();
        (labels.len() > 3).then(|| labels[labels.len() - 3..].join("."))?
    } else {
        name.split_once('.')?.1.to_owned()
    };
    let ok = suffix.contains('.')
        && suffix.len() <= 200
        && suffix
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-');
    ok.then(|| format!("{suffix}/{ipv4}"))
}

/// This machine's rendezvous label (the machine joined through).
pub fn own_rendezvous(read: &TailscaleRead) -> Option<String> {
    let ip = read.self_ipv4.as_deref()?.parse().ok()?;
    rendezvous_label(read.magic_dns.as_deref(), ip)
}

/// The rendezvous label of the tailnet peer at address (the new machine): that peer's Tailscale IPv4, also when the
/// address picked is its IPv6.
pub fn rendezvous_toward(read: &TailscaleRead, address: IpAddr) -> Option<String> {
    let ip = match address {
        IpAddr::V4(v4) => v4,
        IpAddr::V6(_) => peer_ipv4(read.peers.iter().find(|d| d.ips.contains(&address))?)?,
    };
    rendezvous_label(read.magic_dns.as_deref(), ip)
}

/// A peer's first Tailscale IPv4 (100.64.0.0/10), as the peer's own own_rendezvous picks it from its status.
fn peer_ipv4(peer: &goat2_fleet::naming::TailnetDevice) -> Option<Ipv4Addr> {
    peer.ips.iter().find_map(|ip| match ip {
        IpAddr::V4(v4) if goat2_fleet::naming::is_tailscale_cgnat_ipv4(*v4) => Some(*v4),
        _ => None,
    })
}

/// The rendezvous label of the tailnet peer this machine's `tailscale status` lists under the MagicDNS name `name`
/// (lowercase, no trailing dot, as code_join_address returns it): that peer's own name and its first Tailscale IPv4
/// (100.64.0.0/10),
/// the label it computes for itself (own_rendezvous). Nothing resolves the name; a name no listed peer carries, or a
/// peer listed without an IPv4, has none (the join is direct only).
pub fn rendezvous_toward_name(read: &TailscaleRead, name: &str) -> Option<String> {
    let peer = read.peers.iter().find(|d| {
        d.dns_name
            .as_deref()
            .is_some_and(|n| n.trim_end_matches('.').eq_ignore_ascii_case(name))
    })?;
    rendezvous_label(Some(name), peer_ipv4(peer)?)
}

/// rendezvous_toward (an IP) or rendezvous_toward_name (a MagicDNS name) with this computer's `tailscale status`
/// (read off the async runtime). A name is matched against the peers that status lists, never resolved here: only
/// Pen resolves it, at Tailscale's resolver.
pub async fn rendezvous_for(
    probes: Arc<dyn crate::identity::IdentityProbes>,
    target: &CodeJoinTarget,
) -> Option<String> {
    let target = target.clone();
    let read = tokio::task::spawn_blocking(move || probes.tailscale())
        .await
        .ok()?;
    match target {
        CodeJoinTarget::Ip(address) => rendezvous_toward(&read, address),
        CodeJoinTarget::MagicDns { name, .. } => rendezvous_toward_name(&read, &name),
    }
}

/// One pass of the host's code join rendezvous (option C, TS-3) for Pen's lan reconcile loop: opens or renews it with
/// this computer's label while an Add a machine lease is live and closes it once after the last one ends
/// (LanSwitch::rendezvous_due). Returns how soon the loop must come back to renew it.
pub async fn keep_rendezvous(
    node: &goat2_mesh::pen::PenNode,
    switch: &goat2_host_kit::lan_switch::LanSwitch,
) -> Duration {
    use goat2_host_kit::lan_switch::{RENDEZVOUS_REFRESH, RendezvousStep};
    let now = Instant::now();
    match switch.rendezvous_due(now) {
        RendezvousStep::Open => {
            // Sent or not, the next try waits RENDEZVOUS_REFRESH: no MagicDNS name, or an older Pen, does not spin.
            let probes: Arc<dyn crate::identity::IdentityProbes> =
                Arc::new(crate::identity::SystemProbes);
            let read = tokio::task::spawn_blocking(move || probes.tailscale())
                .await
                .ok();
            match read.as_ref().and_then(own_rendezvous) {
                Some(label) => {
                    if let Err(err) = goat2_mesh::pen::set_code_join_relay(node, Some(&label)).await
                    {
                        tracing::debug!(%err, "join.code.relay open failed; retrying later");
                    }
                }
                None => tracing::debug!("no Tailscale MagicDNS name: no code join through a relay"),
            }
        }
        RendezvousStep::Close => {
            if let Err(err) = goat2_mesh::pen::set_code_join_relay(node, None).await {
                tracing::debug!(%err, "join.code.relay close failed; Pen ends it after 10 minutes");
            }
        }
        RendezvousStep::Keep => {}
    }
    if switch.lease_active(now) {
        RENDEZVOUS_REFRESH
    } else {
        Duration::MAX
    }
}

/// The waiting machines in a `code-joins` line, soonest to expire first, at most [MAX_CODE_JOINS]. Pen's
/// `expiresAt` is milliseconds; a request that does not read is left out.
pub fn requests_of(line: &Value) -> Vec<CodeJoinRequest> {
    let mut out: Vec<(i64, CodeJoinRequest)> = line
        .get("requests")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|r| {
            let ms = r.get("expiresAt")?.as_i64()?;
            let at = chrono::DateTime::<chrono::Utc>::from_timestamp_millis(ms)?;
            let v = json!({
                "id": r.get("id")?,
                "name": r.get("name")?,
                "code": r.get("code")?,
                "expiresAt": at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
                "confirmed": r.get("confirmed").and_then(Value::as_bool).unwrap_or(false),
            });
            Some((ms, serde_json::from_value::<CodeJoinRequest>(v).ok()?))
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.id.cmp(&b.1.id)));
    out.into_iter()
        .take(MAX_CODE_JOINS)
        .map(|(_, r)| r)
        .collect()
}

impl CodeJoins {
    /// Parses `address`, resolves any Tailscale rendezvous, and runs `start`.
    pub async fn start_value(
        self: &Arc<Self>,
        data_dir: &Path,
        probes: Arc<dyn crate::identity::IdentityProbes>,
        address: &str,
        name: Option<String>,
    ) -> Result<goat2_contracts::CommandValue, goat2_contracts::CommandError> {
        let target = goat2_host_api::code_join_address::parse_code_join_address(address)
            .map_err(|r| r.command_error())?;
        let rendezvous = rendezvous_for(probes, &target).await;
        let started = self
            .start(data_dir, target, name, rendezvous)
            .await
            .map_err(CodeJoinError::into_command_error)?;
        Ok(goat2_contracts::CommandValue {
            code_join_started: Some(Box::new(started)),
            ..goat2_contracts::CommandValue::default()
        })
    }

    /// Runs `code_join_answer` and wraps the result as a `CommandValue`.
    pub async fn answer_value(
        &self,
        data_dir: &Path,
        id: &str,
        accept: bool,
    ) -> Result<goat2_contracts::CommandValue, goat2_contracts::CommandError> {
        let answer = self
            .answer(data_dir, id, accept)
            .await
            .map_err(CodeJoinError::into_command_error)?;
        Ok(goat2_contracts::CommandValue {
            code_join_answer: Some(Box::new(answer)),
            ..goat2_contracts::CommandValue::default()
        })
    }

    /// Runs `account_join_answer` and wraps the result as a `CommandValue`.
    pub async fn account_join_answer_value(
        &self,
        data_dir: &Path,
        id: &str,
        accept: bool,
    ) -> Result<goat2_contracts::CommandValue, goat2_contracts::CommandError> {
        let answer = self
            .account_joins
            .answer(data_dir, id, accept)
            .await
            .map_err(CodeJoinError::into_command_error)?;
        Ok(goat2_contracts::CommandValue {
            account_join_answer: Some(Box::new(answer)),
            ..goat2_contracts::CommandValue::default()
        })
    }

    /// `code_join_start`: Pen's `join.code` toward target (an IP on the channel's direct port, or a MagicDNS name
    /// and its port once Pen's `status` lists join.code.magicdns/1); the code it answers. With `rendezvous`
    /// (rendezvous_toward) Pen meets the other machine on a relay when the address does not answer.
    pub async fn start(
        self: &Arc<Self>,
        data_dir: &Path,
        target: CodeJoinTarget,
        name: Option<String>,
        rendezvous: Option<String>,
    ) -> Result<CodeJoinStarted, CodeJoinError> {
        self.prune();
        if target.needs_magicdns() {
            // Fail closed: no status, or a status without the feature, never sends the name. The receiving Pen still
            // checks the address itself (a Pen replaced by an older one after this refuses the name).
            let status = crate::identity::pen_request(data_dir, json!({"op": "status"}))
                .await
                .map_err(|e| match e {
                    crate::identity::IdentityError::Invalid(t)
                    | crate::identity::IdentityError::Unavailable(t) => {
                        CodeJoinError::Unavailable(t)
                    }
                })?;
            check_pen_supports(&target, &status).map_err(CodeJoinError::Refused)?;
        }
        let node = goat2_host_peer::pen::pen_node(data_dir);
        let port = crate::tailnet::direct_port(node.channel);
        let stream = tokio::time::timeout(Duration::from_secs(5), goat2_mesh::pen::connect(&node))
            .await
            .map_err(|_| CodeJoinError::Unavailable("This machine's Pen did not answer.".into()))?
            .map_err(|_| CodeJoinError::Unavailable("This machine's Pen is not running.".into()))?;
        let (read, write) = tokio::io::split(stream);
        let mut reader: Reader = BufReader::new(Box::new(read));
        let mut writer: Writer = Box::new(write);
        let mut request = json!({"op": "join.code", "address": target.pen_address(port)});
        if let Some(name) = name {
            request["name"] = json!(name);
        }
        if let Some(label) = rendezvous {
            request["rendezvous"] = json!(label);
        }
        let mut line = serde_json::to_vec(&request).map_err(|_| {
            CodeJoinError::Unavailable("This machine's Pen request could not be encoded.".into())
        })?;
        line.push(b'\n');
        writer.write_all(&line).await.map_err(|_| {
            CodeJoinError::Unavailable("This machine's Pen closed the connection.".into())
        })?;
        let first = read_line(&mut reader, START_TIMEOUT).await?;
        if let Some(text) = pen_text(&first) {
            return Err(if text.starts_with("unknown op") {
                CodeJoinError::Unavailable(
                    "This machine's Pen is too old to join with a code.".into(),
                )
            } else {
                CodeJoinError::Invalid(text)
            });
        }
        let started: CodeJoinStarted = serde_json::from_value(json!({
            "joinId": new_id(),
            "code": first.get("code"),
            "nodeId": first.get("node"),
        }))
        .map_err(|_| {
            CodeJoinError::Unavailable("This machine's Pen gave an answer GOAT cannot read.".into())
        })?;
        self.started
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(
                started.join_id.clone(),
                Started {
                    reader,
                    writer,
                    at: Instant::now(),
                },
            );
        // A start nobody finishes is dropped after ABANDONED_AFTER (its Pen connection closes, which cancels it), with
        // or without another start.
        let this = Arc::downgrade(self);
        tokio::spawn(async move {
            tokio::time::sleep(ABANDONED_AFTER).await;
            if let Some(this) = this.upgrade() {
                this.prune();
            }
        });
        Ok(started)
    }

    /// `code_join_finish`: `confirm` or `cancel` on the started join, then how it ended.
    pub async fn finish(
        &self,
        join_id: &str,
        confirm: bool,
    ) -> Result<CodeJoinResult, CodeJoinError> {
        let taken = self
            .started
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(join_id);
        let Some(mut s) = taken else {
            // A confirmed join still waiting on the other machine: without confirm, this machine's person cancels it
            // (its Pen connection closes, which ends the join on both machines).
            let waiting = self
                .confirmed
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .remove(join_id);
            return match waiting {
                Some(cancel) if !confirm => {
                    let _ = cancel.send(());
                    Ok(CodeJoinResult {
                        outcome: CodeJoinOutcome::Cancelled,
                        machines: None,
                        message: None,
                    })
                }
                Some(cancel) => {
                    // A second confirm changes nothing: the first one is still waiting.
                    self.confirmed
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .insert(join_id.to_owned(), cancel);
                    Err(CodeJoinError::Invalid(
                        "This join is already waiting on the other machine.".into(),
                    ))
                }
                None => Err(CodeJoinError::UnknownJoin),
            };
        };
        let op = if confirm { "confirm" } else { "cancel" };
        let line = format!("{{\"op\":\"{op}\"}}\n");
        if s.writer.write_all(line.as_bytes()).await.is_err() {
            return Ok(CodeJoinResult {
                outcome: CodeJoinOutcome::Failed,
                machines: None,
                message: Some("This machine's Pen closed the join.".into()),
            });
        }
        if !confirm {
            // A cancel ends the session at once; what Pen says after it changes nothing for the person.
            let _ = read_line(&mut s.reader, Duration::from_secs(5)).await;
            return Ok(CodeJoinResult {
                outcome: CodeJoinOutcome::Cancelled,
                machines: None,
                message: None,
            });
        }
        let (cancel, cancelled) = tokio::sync::oneshot::channel();
        self.confirmed
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(join_id.to_owned(), cancel);
        let ended = tokio::select! {
            r = read_line(&mut s.reader, FINISH_TIMEOUT) => Some(r),
            _ = cancelled => None,
        };
        self.confirmed
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(join_id);
        let Some(ended) = ended else {
            // Cancelled while waiting: dropping the connection tells Pen.
            drop(s);
            return Ok(CodeJoinResult {
                outcome: CodeJoinOutcome::Cancelled,
                machines: None,
                message: None,
            });
        };
        match ended {
            Ok(last) => Ok(outcome_of(&last)),
            Err(CodeJoinError::Unavailable(message) | CodeJoinError::Invalid(message)) => {
                Ok(CodeJoinResult {
                    outcome: CodeJoinOutcome::Failed,
                    machines: None,
                    message: Some(message),
                })
            }
            Err(e @ (CodeJoinError::UnknownJoin | CodeJoinError::Refused(_))) => Err(e),
        }
    }

    /// Drops started joins nobody finished (their Pen connection closes, which cancels them).
    fn prune(&self) {
        self.started
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .retain(|_, s| s.at.elapsed() < ABANDONED_AFTER);
    }

    /// The machines waiting to join through this one; starts following Pen on first use.
    pub fn waiting(
        self: &Arc<Self>,
        data_dir: &Path,
        on_change: Arc<dyn Fn() + Send + Sync>,
    ) -> Vec<CodeJoinRequest> {
        if self.watcher.set(()).is_ok() && tokio::runtime::Handle::try_current().is_ok() {
            let this = Arc::downgrade(self);
            let dir = data_dir.to_path_buf();
            tokio::spawn(async move { watch(this, dir, on_change).await });
        }
        self.waiting
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    fn set_waiting(&self, next: Vec<CodeJoinRequest>) -> bool {
        let mut cur = self.waiting.lock().unwrap_or_else(|p| p.into_inner());
        if *cur == next {
            return false;
        }
        *cur = next;
        true
    }

    /// Pending account-join approval state (watching Pen's `pending.watch`).
    pub fn account_joins(&self) -> &Arc<crate::account_join::AccountJoins> {
        &self.account_joins
    }

    /// `code_join_answer`: Pen's `join.code.answer`.
    pub async fn answer(
        &self,
        data_dir: &Path,
        id: &str,
        accept: bool,
    ) -> Result<CodeJoinAnswer, CodeJoinError> {
        let v = crate::identity::pen_request(
            data_dir,
            json!({"op": "join.code.answer", "id": id, "accept": accept}),
        )
        .await
        .map_err(|e| match e {
            crate::identity::IdentityError::Invalid(t) if t.starts_with("unknown op") => {
                CodeJoinError::Unavailable(
                    "This machine's Pen is too old to answer a code join.".into(),
                )
            }
            crate::identity::IdentityError::Invalid(t) => CodeJoinError::Invalid(t),
            crate::identity::IdentityError::Unavailable(t) => CodeJoinError::Unavailable(t),
        })?;
        let state = match v.get("state").and_then(Value::as_str) {
            Some("accepted") => CodeJoinAnswerState::Accepted,
            Some("declined") => CodeJoinAnswerState::Declined,
            Some("absent") => CodeJoinAnswerState::Absent,
            _ => {
                return Err(CodeJoinError::Unavailable(
                    "This machine's Pen gave an answer GOAT cannot read.".into(),
                ));
            }
        };
        Ok(CodeJoinAnswer {
            id: id.to_owned(),
            state,
        })
    }
}

/// Follows `join.code.watch` for as long as the host lives, reconnecting every [WATCH_RETRY]; while Pen is away (or
/// too old) nobody is waiting.
async fn watch(
    this: std::sync::Weak<CodeJoins>,
    dir: PathBuf,
    on_change: Arc<dyn Fn() + Send + Sync>,
) {
    loop {
        let node = goat2_host_peer::pen::pen_node(&dir);
        if let Ok(Ok(stream)) =
            tokio::time::timeout(Duration::from_secs(5), goat2_mesh::pen::connect(&node)).await
        {
            let (read, mut write) = tokio::io::split(stream);
            let mut reader = BufReader::new(read);
            if write
                .write_all(b"{\"op\":\"join.code.watch\"}\n")
                .await
                .is_ok()
            {
                loop {
                    let mut buf = Vec::new();
                    match (&mut reader)
                        .take(LINE_CAP)
                        .read_until(b'\n', &mut buf)
                        .await
                    {
                        Ok(n) if n > 0 => {}
                        _ => break,
                    }
                    let Ok(line) = serde_json::from_slice::<Value>(&buf) else {
                        break;
                    };
                    if line.get("t").and_then(Value::as_str) != Some("code-joins") {
                        break;
                    }
                    let Some(this) = this.upgrade() else {
                        return;
                    };
                    if this.set_waiting(requests_of(&line)) {
                        on_change();
                    }
                }
            }
        }
        let Some(this) = this.upgrade() else {
            return;
        };
        if this.set_waiting(Vec::new()) {
            on_change();
        }
        drop(this);
        tokio::time::sleep(WATCH_RETRY).await;
    }
}

#[cfg(test)]
#[path = "code_join_tests.rs"]
mod tests;
