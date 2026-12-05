//! Joining with a six-digit code shown on both screens, without an account or a relay (PRD part10 identity.md J2 / J3 /
//! J4, index.md done condition 2; Pen contract v1.10 "Code join"; lane goat2_pen_connection_path_join slice 3).
//!
//! The new machine: `code_join_start` opens Pen's `join.code` op toward a tailnet address and answers the code Pen read
//! from the handshake; the Pen connection stays open in [CodeJoins] until `code_join_finish` sends `confirm` or
//! `cancel` and reads how it ended. The machine joined through: a watcher follows Pen's `join.code.watch` and
//! publishes the waiting machines in `host_status.codeJoins`; `code_join_answer` is Pen's `join.code.answer`.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use goat2_contracts::{
    CodeJoinAnswer, CodeJoinAnswerState, CodeJoinOutcome, CodeJoinRequest, CodeJoinResult,
    CodeJoinStarted, MAX_CODE_JOINS,
};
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
}

/// This host's code joins, both sides.
#[derive(Default)]
pub struct CodeJoins {
    started: Mutex<HashMap<String, Started>>,
    /// Confirmed joins waiting on the other machine: a `code_join_finish` without confirm ends them.
    confirmed: Mutex<HashMap<String, tokio::sync::oneshot::Sender<()>>>,
    waiting: Mutex<Vec<CodeJoinRequest>>,
    watcher: OnceLock<()>,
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
    /// `code_join_start`: Pen's `join.code` toward `address` on the channel's direct port; the code it answers.
    pub async fn start(
        self: &Arc<Self>,
        data_dir: &Path,
        address: IpAddr,
        name: Option<String>,
    ) -> Result<CodeJoinStarted, CodeJoinError> {
        self.prune();
        let node = goat2_host_peer::pen::pen_node(data_dir);
        let port = crate::tailnet::direct_port(node.channel);
        let stream = tokio::time::timeout(Duration::from_secs(5), goat2_mesh::pen::connect(&node))
            .await
            .map_err(|_| CodeJoinError::Unavailable("This machine's Pen did not answer.".into()))?
            .map_err(|_| CodeJoinError::Unavailable("This machine's Pen is not running.".into()))?;
        let (read, write) = tokio::io::split(stream);
        let mut reader: Reader = BufReader::new(Box::new(read));
        let mut writer: Writer = Box::new(write);
        let mut request =
            json!({"op": "join.code", "address": SocketAddr::new(address, port).to_string()});
        if let Some(name) = name {
            request["name"] = json!(name);
        }
        let mut line = serde_json::to_vec(&request).expect("json");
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
            Err(CodeJoinError::UnknownJoin) => Err(CodeJoinError::UnknownJoin),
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
