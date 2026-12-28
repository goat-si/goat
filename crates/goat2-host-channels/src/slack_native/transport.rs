//! The native Slack runtime as the host's [SlackTransport]: the same `slack/*` methods, params,
//! answers and events as the engine-helper's JSONL protocol (`apps/engine-helper/src/slack/ipc.ts`),
//! served in-process. Tokens arrive only in request params, are taken out of them into zeroizing
//! holders, and never appear in an answer, an event or a log line.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Map, Value};
use tokio::sync::{mpsc, oneshot};

use super::error::SlackError;
use super::sidecar::{DEFAULT_ACK_TIMEOUT, ReconnectPolicy, Sidecar, SidecarHooks};
use super::streams::StreamRegistry;
use super::web_api::{SLACK_API_BASE_URL, SlackHttp};
use crate::slack_transport::{SlackBridgeEvent, SlackTransport, SlackTransportError};

/// How the runtime is built (tests point it at a mock Slack).
#[derive(Debug, Clone)]
pub struct NativeSlackOptions {
    pub api_base_url: String,
    /// How long an inbound message waits for the host's commit before Slack is left un-ACKed, at
    /// most [DEFAULT_ACK_TIMEOUT] (inside Slack's 3 s ACK window).
    pub handoff_timeout: Duration,
    pub reconnect: ReconnectPolicy,
    /// Test seam: see [SlackHttp::host_rewrite].
    pub(crate) host_rewrite: Option<String>,
}

impl Default for NativeSlackOptions {
    fn default() -> Self {
        Self {
            api_base_url: SLACK_API_BASE_URL.to_owned(),
            handoff_timeout: DEFAULT_ACK_TIMEOUT,
            reconnect: ReconnectPolicy::default(),
            host_rewrite: None,
        }
    }
}

/// One running Slack connection.
pub(super) struct Connection {
    pub(super) sidecar: Arc<Sidecar>,
    pub(super) streams: Arc<Mutex<StreamRegistry>>,
    /// Posts run one at a time so a failure can tell whether this post's request was sent.
    pub(super) post_lock: tokio::sync::Mutex<()>,
}

type Handoffs = Mutex<HashMap<String, oneshot::Sender<Result<(), String>>>>;

pub(super) struct Runtime {
    pub(super) http: Arc<SlackHttp>,
    events: mpsc::UnboundedSender<SlackBridgeEvent>,
    pub(super) connections: Mutex<HashMap<String, Arc<Connection>>>,
    handoffs: Handoffs,
    closed: AtomicBool,
    pub(super) handoff_timeout: Duration,
    pub(super) reconnect: ReconnectPolicy,
}

impl Runtime {
    pub(super) fn connections(
        &self,
    ) -> std::sync::MutexGuard<'_, HashMap<String, Arc<Connection>>> {
        self.connections.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn handoffs(
        &self,
    ) -> std::sync::MutexGuard<'_, HashMap<String, oneshot::Sender<Result<(), String>>>> {
        self.handoffs.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub(super) fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    pub(super) fn hooks(self: &Arc<Self>, connection_id: &str) -> Arc<dyn SidecarHooks> {
        Arc::new(ConnectionHooks {
            connection_id: connection_id.to_owned(),
            runtime: Arc::downgrade(self),
        })
    }

    /// `slack/inbound_result`: settles a pending handoff.
    pub(super) fn settle_handoff(
        &self,
        handoff_id: &str,
        ok: bool,
        reason: Option<String>,
    ) -> bool {
        let Some(pending) = self.handoffs().remove(handoff_id) else {
            return false;
        };
        let outcome = if ok {
            Ok(())
        } else {
            let reason = reason.unwrap_or_else(|| "refused".into());
            Err(format!("host did not commit the Slack message: {reason}"))
        };
        let _ = pending.send(outcome);
        true
    }

    /// Stops every connection and fails every pending handoff (the host closed Slack).
    fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        let connections: Vec<_> = self.connections().drain().map(|(_, c)| c).collect();
        for connection in connections {
            connection.sidecar.shutdown("host closed the Slack helper");
        }
        let pending: Vec<_> = self.handoffs().drain().map(|(_, tx)| tx).collect();
        for tx in pending {
            let _ = tx.send(Err("Slack helper closed".into()));
        }
    }
}

/// A connection's events and handoffs, tagged with its id, on the host's event channel.
struct ConnectionHooks {
    connection_id: String,
    runtime: Weak<Runtime>,
}

/// Removes a handoff the host never answered (timed out or cancelled).
struct PendingHandoff {
    runtime: Arc<Runtime>,
    id: String,
}

impl Drop for PendingHandoff {
    fn drop(&mut self) {
        self.runtime.handoffs().remove(&self.id);
    }
}

#[async_trait]
impl SidecarHooks for ConnectionHooks {
    fn emit(&self, event: Value) {
        // Inbound and ACK events stay local in the helper too; only these reach the host.
        if let Some(runtime) = self.runtime.upgrade() {
            let _ = runtime.events.send(SlackBridgeEvent::Sidecar {
                connection_id: self.connection_id.clone(),
                event,
            });
        }
    }

    async fn hand_off(&self, envelope: Value) -> Result<(), String> {
        let Some(runtime) = self.runtime.upgrade() else {
            return Err("Slack helper closed".into());
        };
        if runtime.is_closed() {
            return Err("Slack helper closed".into());
        }
        let handoff_id = uuid::Uuid::new_v4().to_string();
        let (tx, rx) = oneshot::channel();
        runtime.handoffs().insert(handoff_id.clone(), tx);
        let _pending = PendingHandoff {
            runtime: runtime.clone(),
            id: handoff_id.clone(),
        };
        let sent = runtime.events.send(SlackBridgeEvent::Inbound {
            connection_id: self.connection_id.clone(),
            handoff_id,
            envelope,
        });
        if sent.is_err() {
            return Err("the host is not reading Slack events".into());
        }
        drop(runtime);
        rx.await
            .unwrap_or_else(|_| Err("Slack helper closed".into()))
    }
}

/// The host's Slack transport, served in this process.
pub struct NativeSlackTransport {
    runtime: Arc<Runtime>,
}

impl NativeSlackTransport {
    pub fn new(
        events: mpsc::UnboundedSender<SlackBridgeEvent>,
        options: NativeSlackOptions,
    ) -> Result<Arc<Self>, SlackTransportError> {
        let mut http = SlackHttp::new(&options.api_base_url)
            .map_err(|e: SlackError| SlackTransportError::NotSent(e.redacted()))?;
        http.host_rewrite = options.host_rewrite;
        Ok(Arc::new(Self {
            runtime: Arc::new(Runtime {
                http: Arc::new(http),
                events,
                connections: Mutex::default(),
                handoffs: Mutex::default(),
                closed: AtomicBool::new(false),
                handoff_timeout: options.handoff_timeout,
                reconnect: options.reconnect,
            }),
        }))
    }
}

struct AbortOnDrop(tokio::task::AbortHandle);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[async_trait]
impl SlackTransport for NativeSlackTransport {
    async fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, SlackTransportError> {
        if self.runtime.is_closed() {
            return Err(SlackTransportError::NotSent(
                "the native Slack runtime is closed".into(),
            ));
        }
        let params = match params {
            Value::Object(map) => map,
            _ => Map::new(),
        };
        let runtime = self.runtime.clone();
        let method = method.to_owned();
        // Like a request in the helper's hands, the work goes on when the caller stops waiting:
        // a post that may already be on its way is never cut off half-sent.
        // These two only read: they end with their caller, so a lookup that was given up or turned
        // off does not reach Slack later.
        let ends_with_caller =
            matches!(method.as_str(), "slack/channel_info" | "slack/user_lookup");
        let task = tokio::spawn(async move { runtime.dispatch(&method, params).await });
        let _abort = ends_with_caller.then(|| AbortOnDrop(task.abort_handle()));
        match tokio::time::timeout(timeout, task).await {
            Ok(Ok(Ok(answer))) => Ok(answer),
            Ok(Ok(Err(error))) => Err(error.into_transport()),
            Ok(Err(join)) => Err(SlackTransportError::Lost(format!(
                "the Slack request task ended: {join}"
            ))),
            Err(_) => Err(SlackTransportError::Timeout(timeout)),
        }
    }

    async fn close(&self) {
        let first = !self.runtime.is_closed();
        self.runtime.close();
        if first {
            let _ = self.runtime.events.send(SlackBridgeEvent::Exited {
                reason: "the native Slack runtime closed".into(),
            });
        }
    }
}
