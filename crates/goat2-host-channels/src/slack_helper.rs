//! The host's Slack helper process: one engine-helper (`apps/engine-helper`, `slack/*` methods of
//! its JSONL protocol) started on first use, in its own process group and without the host's
//! identity in its environment. Tokens travel only in request params on its stdin.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use goat2_engine_sdk::HelperLaunch;
use goat2_engine_sdk::process::ChildProcess;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::ChildStdin;
use tokio::sync::{mpsc, oneshot};

/// What the helper reports outside request answers.
#[derive(Debug, Clone, PartialEq)]
pub enum SlackBridgeEvent {
    /// A Slack message for the host to commit; answer with `slack/inbound_result`.
    Inbound {
        connection_id: String,
        handoff_id: String,
        envelope: Value,
    },
    /// A sidecar status, lease or revocation event (already redacted by the helper).
    Sidecar { connection_id: String, event: Value },
    /// The helper process ended: every bridge it ran is gone.
    Exited { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SlackTransportError {
    /// The request never reached the helper (no helper, or it was gone before the write).
    #[error("the Slack helper is not running: {0}")]
    NotSent(String),
    /// The helper ended while it held the request: the outcome is unknown.
    #[error("the Slack helper stopped during the request: {0}")]
    Lost(String),
    /// The helper answered that it cannot serve the request (for example no running bridge).
    #[error("the Slack helper is not available: {0}")]
    Unavailable(String),
    #[error("Slack refused: {0}")]
    Refused(String),
    /// Slack answered `ok: false` (or a 4xx): nothing was done. `slack_error` is Slack's own code
    /// (`not_allowed`, `missing_scope`, ...), already redacted by the helper.
    #[error("Slack answered {slack_error}: {message}")]
    Slack {
        slack_error: String,
        message: String,
    },
    #[error("the Slack helper failed ({code}): {message}")]
    Failed { code: String, message: String },
    #[error("the Slack helper did not answer within {0:?}")]
    Timeout(Duration),
}

impl SlackTransportError {
    /// Slack's own error code, when Slack refused the call.
    pub fn slack_error(&self) -> Option<&str> {
        match self {
            Self::Slack { slack_error, .. } => Some(slack_error),
            _ => None,
        }
    }

    /// The workspace or app cannot use this Slack method (Lane 1 `SLACK_NATIVE_UNAVAILABLE_ERRORS`):
    /// the host falls back (a reaction for a status, the outbox for a stream).
    pub fn native_unavailable(&self) -> bool {
        matches!(
            self.slack_error(),
            Some(
                "unknown_method"
                    | "method_not_supported"
                    | "not_allowed"
                    | "missing_scope"
                    | "feature_not_enabled"
            )
        )
    }
}

/// The host's side of the Slack helper's JSONL protocol; tests replace it with a fake.
#[async_trait]
pub trait SlackTransport: Send + Sync {
    async fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, SlackTransportError>;

    /// Ends the helper (host shutdown).
    async fn close(&self) {}
}

type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, SlackTransportError>>>>>;

/// A running engine-helper process serving `slack/*`.
pub struct SlackHelperProcess {
    stdin: tokio::sync::Mutex<Option<ChildStdin>>,
    pending: Pending,
    next_id: AtomicU64,
    child: tokio::sync::Mutex<ChildProcess>,
    alive: Arc<AtomicBool>,
}

impl SlackHelperProcess {
    /// Starts the helper; its events go to `events` until it exits (then [SlackBridgeEvent::Exited]).
    pub fn spawn(
        launch: &HelperLaunch,
        events: mpsc::UnboundedSender<SlackBridgeEvent>,
    ) -> Result<Arc<Self>, SlackTransportError> {
        // The engine helper's own command: its Node runtime, heap ceiling and variables.
        let spec = launch.command();
        let mut process = ChildProcess::spawn(&spec).map_err(|err| {
            SlackTransportError::NotSent(format!(
                "could not start {}: {err}",
                launch.node.display()
            ))
        })?;
        let (Some(stdin), Some(stdout)) = (process.take_stdin(), process.take_stdout()) else {
            process.kill_group();
            return Err(SlackTransportError::NotSent(
                "the helper has no stdio".into(),
            ));
        };
        let pending: Pending = Arc::default();
        let alive = Arc::new(AtomicBool::new(true));
        tokio::spawn(read_loop(stdout, pending.clone(), alive.clone(), events));
        Ok(Arc::new(Self {
            stdin: tokio::sync::Mutex::new(Some(stdin)),
            pending,
            next_id: AtomicU64::new(1),
            child: tokio::sync::Mutex::new(process),
            alive,
        }))
    }

    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl SlackTransport for SlackHelperProcess {
    async fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, SlackTransportError> {
        if !self.is_alive() {
            return Err(SlackTransportError::NotSent(
                "the Slack helper exited".into(),
            ));
        }
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        self.pending
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(id, tx);
        let mut line = serde_json::to_vec(&json!({ "id": id, "method": method, "params": params }))
            .map_err(|err| SlackTransportError::Failed {
                code: "bad_request".into(),
                message: err.to_string(),
            })?;
        line.push(b'\n');
        {
            let mut stdin = self.stdin.lock().await;
            let written = match stdin.as_mut() {
                Some(pipe) => pipe.write_all(&line).await.and(pipe.flush().await),
                None => Err(std::io::Error::other("stdin closed")),
            };
            if written.is_err() {
                self.pending
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .remove(&id);
                return Err(SlackTransportError::NotSent(
                    "the Slack helper's stdin is closed".into(),
                ));
            }
        }
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(answer)) => answer,
            Ok(Err(_)) => Err(SlackTransportError::Lost("the Slack helper exited".into())),
            Err(_) => {
                self.pending
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .remove(&id);
                Err(SlackTransportError::Timeout(timeout))
            }
        }
    }

    async fn close(&self) {
        // Closing stdin tells the helper to stop its sidecars; the group is ended after a grace.
        self.stdin.lock().await.take();
        let mut child = self.child.lock().await;
        let _ = tokio::time::timeout(Duration::from_secs(3), child.shutdown()).await;
        child.kill_group();
    }
}

async fn read_loop(
    stdout: tokio::process::ChildStdout,
    pending: Pending,
    alive: Arc<AtomicBool>,
    events: mpsc::UnboundedSender<SlackBridgeEvent>,
) {
    let mut lines = BufReader::new(stdout).lines();
    let reason = loop {
        match lines.next_line().await {
            Ok(Some(line)) => handle_line(&line, &pending, &events),
            Ok(None) => break "the Slack helper exited".to_owned(),
            Err(err) => break format!("reading the Slack helper failed: {err}"),
        }
    };
    alive.store(false, Ordering::SeqCst);
    let waiting: Vec<_> = pending
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .drain()
        .collect();
    for (_, tx) in waiting {
        let _ = tx.send(Err(SlackTransportError::Lost(reason.clone())));
    }
    let _ = events.send(SlackBridgeEvent::Exited { reason });
}

fn handle_line(line: &str, pending: &Pending, events: &mpsc::UnboundedSender<SlackBridgeEvent>) {
    let Ok(Value::Object(frame)) = serde_json::from_str::<Value>(line) else {
        tracing::debug!(len = line.len(), "Slack helper wrote a non-JSON line");
        return;
    };
    if let Some(id) = frame.get("id").and_then(Value::as_u64) {
        let answer = match (frame.get("result"), frame.get("error")) {
            (_, Some(error)) => Err(transport_error(error)),
            (Some(result), None) => Ok(result.clone()),
            (None, None) => Ok(Value::Null),
        };
        if let Some(tx) = pending
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&id)
        {
            let _ = tx.send(answer);
        }
        return;
    }
    let Some(event) = frame.get("event") else {
        return;
    };
    let text = |key: &str| {
        event
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    match event.get("type").and_then(Value::as_str) {
        Some("slack_inbound") => {
            let _ = events.send(SlackBridgeEvent::Inbound {
                connection_id: text("connectionId"),
                handoff_id: text("handoffId"),
                envelope: event.get("envelope").cloned().unwrap_or(Value::Null),
            });
        }
        Some("slack_event") => {
            let _ = events.send(SlackBridgeEvent::Sidecar {
                connection_id: text("connectionId"),
                event: event.get("event").cloned().unwrap_or(Value::Null),
            });
        }
        _ => {}
    }
}

/// The error object of a helper answer as the host's transport error (the native runtime maps
/// its own failures through the same function).
pub(crate) fn transport_error(error: &Value) -> SlackTransportError {
    let code = error
        .get("code")
        .and_then(Value::as_str)
        .unwrap_or("transport")
        .to_owned();
    let message = error
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    match code.as_str() {
        "refused" => SlackTransportError::Refused(message),
        "unavailable" => SlackTransportError::Unavailable(message),
        "slack_error" => SlackTransportError::Slack {
            slack_error: error
                .get("slackError")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_owned(),
            message,
        },
        _ => SlackTransportError::Failed { code, message },
    }
}
#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    /// The real engine-helper entry (Node strips the TypeScript types) answers `slack/*` over the
    /// same stdio the host uses, and ends when the host closes it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_engine_helper_process_serves_slack_requests_over_jsonl() {
        let entry =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../apps/engine-helper/src/main.ts");
        let launch = HelperLaunch::new("node", entry);
        let (events_tx, mut events) = mpsc::unbounded_channel();
        let helper = SlackHelperProcess::spawn(&launch, events_tx).expect("helper starts");

        // The first answer proves the child is up (bounded generously for a loaded machine).
        let stopped = helper
            .request(
                "slack/stop",
                json!({ "connectionId": "slack-probe" }),
                Duration::from_secs(30),
            )
            .await
            .expect("helper answers");
        assert_eq!(stopped, json!({ "stopped": false }));

        let missing = helper
            .request(
                "slack/status",
                json!({ "connectionId": "slack-probe" }),
                Duration::from_secs(10),
            )
            .await
            .unwrap_err();
        assert!(
            matches!(missing, SlackTransportError::Unavailable(ref m) if m.contains("not running")),
            "{missing:?}"
        );
        let bad = helper
            .request("slack/post", json!({}), Duration::from_secs(10))
            .await
            .unwrap_err();
        assert!(
            matches!(bad, SlackTransportError::Failed { ref code, .. } if code == "bad_request"),
            "{bad:?}"
        );

        helper.close().await;
        let exited = tokio::time::timeout(Duration::from_secs(10), events.recv())
            .await
            .expect("exit reported")
            .expect("event");
        assert!(
            matches!(exited, SlackBridgeEvent::Exited { .. }),
            "{exited:?}"
        );
        let after = helper
            .request(
                "slack/stop",
                json!({ "connectionId": "x" }),
                Duration::from_secs(5),
            )
            .await
            .unwrap_err();
        assert!(
            matches!(after, SlackTransportError::NotSent(_)),
            "{after:?}"
        );
    }
}
