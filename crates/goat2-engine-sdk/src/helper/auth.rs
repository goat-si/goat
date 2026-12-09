//! Helper sign-in flows: one helper process per flow, watched until it reaches a final phase.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{SystemTime, UNIX_EPOCH};

use goat2_contracts::{CredentialOwner, ProviderAuthPhase, ProviderAuthState, ProviderInstanceId};
use goat2_engine_api::{EngineError, ProviderTarget, SEND_REFUSED_MEMORY_WITHDRAWN};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::session::{Client, launch_json};
use super::{HelperEngine, PROTOCOL_VERSION, SHUTDOWN_TIMEOUT};
use crate::helper_redaction::HelperRedaction;
use crate::jsonl::{CallError, Inbound, RemoteError};
use crate::process::ChildProcess;

/// Percent-encode a provider instance id for a single directory segment so no path traversal is possible.
pub(super) fn encode_path_segment(id: &str) -> String {
    let mut out = String::with_capacity(id.len());
    for byte in id.bytes() {
        if byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_' {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    if out.is_empty() {
        "default".to_owned()
    } else {
        out
    }
}

pub(super) fn next_auth_flow_id() -> String {
    static NEXT_FLOW: AtomicU64 = AtomicU64::new(1);
    let seq = NEXT_FLOW.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("cursor-auth-{}-{nanos}-{seq}", std::process::id())
}

pub(super) fn is_terminal_auth_phase(phase: &ProviderAuthPhase) -> bool {
    matches!(
        phase,
        ProviderAuthPhase::Succeeded | ProviderAuthPhase::Failed | ProviderAuthPhase::Cancelled
    )
}

pub(super) fn terminal_auth_state(
    instance_id: &ProviderInstanceId,
    flow_id: Option<String>,
    phase: ProviderAuthPhase,
    message: &str,
) -> ProviderAuthState {
    ProviderAuthState {
        instance_id: instance_id.clone(),
        phase,
        flow_id,
        authorization_url: None,
        expires_at: None,
        message: Some(message.to_owned()),
        methods: None,
        interaction: Some(None),
        credential_owner: Some(CredentialOwner::T3),
    }
}

pub(super) fn scrub_auth_state(state: &mut ProviderAuthState) {
    HelperRedaction::default().scrub_opt_string(&mut state.message);
}

pub(super) fn auth_error(error: CallError) -> EngineError {
    let redaction = HelperRedaction::default();
    match error {
        CallError::Remote(RemoteError { code, message }) => {
            let message = redaction.scrub_text(&message);
            match code.as_deref() {
                Some("unsupported") => EngineError::Unsupported(message),
                Some("unavailable") => EngineError::Unavailable(message),
                _ => EngineError::StartFailed(message),
            }
        }
        CallError::Transport(reason) => EngineError::Transport(format!(
            "engine helper exited before answering: {}",
            redaction.scrub_text(&reason)
        )),
        CallError::Timeout(after) => {
            EngineError::Transport(format!("engine helper did not answer within {after:?}"))
        }
        other @ (CallError::SendRefused | CallError::NotSent(_)) => {
            EngineError::Transport(redaction.scrub_text(&other.to_string()))
        }
    }
}

pub(super) struct AuthFlow {
    pub(super) id: String,
    pub(super) instance_id: ProviderInstanceId,
    pub(super) client: Arc<Client>,
    pub(super) process: Arc<tokio::sync::Mutex<Option<ChildProcess>>>,
    pub(super) updates: Mutex<Option<mpsc::UnboundedSender<ProviderAuthState>>>,
}

/// Ensures a flow taken out of `AuthFlows` still kills its helper process group if the calling
/// async task is cancelled before `shutdown_process().await` finishes.
pub(super) struct KillOnDrop(Option<Arc<AuthFlow>>);

impl KillOnDrop {
    pub(super) fn new(flow: Arc<AuthFlow>) -> Self {
        Self(Some(flow))
    }

    pub(super) fn disarm(&mut self) {
        self.0 = None;
    }
}

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        if let Some(flow) = self.0.take() {
            flow.kill_sync();
        }
    }
}

impl AuthFlow {
    pub(super) fn ended(&self) -> bool {
        self.updates.lock().map(|u| u.is_none()).unwrap_or(true)
    }

    pub(super) fn publish(&self, state: ProviderAuthState) {
        let Ok(mut updates) = self.updates.lock() else {
            return;
        };
        let Some(sender) = updates.as_ref() else {
            return;
        };
        let terminal = is_terminal_auth_phase(&state.phase);
        let _ = sender.send(state);
        if terminal {
            *updates = None;
        }
    }

    pub(super) async fn shutdown_process(&self) {
        let process = self.process.lock().await.take();
        if let Some(mut process) = process {
            let _ = self
                .client
                .call("shutdown", json!({}), SHUTDOWN_TIMEOUT)
                .await;
            self.client.connection.close_input().await;
            process.shutdown().await;
        }
    }

    pub(super) async fn cancel_and_shutdown(self: &Arc<Self>, target: &ProviderTarget) {
        let mut kill_guard = KillOnDrop::new(Arc::clone(self));
        if !self.ended() {
            let _ = self
                .client
                .call(
                    "auth.cancel",
                    json!({
                        "protocol": PROTOCOL_VERSION,
                        "engine": HelperEngine::Cursor.wire_name(),
                        "instanceId": target.instance_id,
                        "credentialPath": Value::Null,
                        "launch": launch_json(target.launch.as_ref()),
                        "flowId": self.id,
                    }),
                    SHUTDOWN_TIMEOUT,
                )
                .await;
            self.publish(terminal_auth_state(
                &self.instance_id,
                Some(self.id.clone()),
                ProviderAuthPhase::Cancelled,
                "Cursor sign-in was cancelled.",
            ));
        }
        self.shutdown_process().await;
        kill_guard.disarm();
    }

    pub(super) fn kill_sync(&self) {
        self.publish(terminal_auth_state(
            &self.instance_id,
            Some(self.id.clone()),
            ProviderAuthPhase::Cancelled,
            "Cursor sign-in was cancelled.",
        ));
        if let Ok(mut guard) = self.process.try_lock()
            && let Some(mut process) = guard.take()
        {
            process.kill_group();
        }
    }
}

#[derive(Default)]
pub(super) struct AuthFlows {
    flows: Mutex<HashMap<String, Arc<AuthFlow>>>,
}

impl AuthFlows {
    pub(super) fn replace(&self, instance_id: &str, flow: Arc<AuthFlow>) -> Option<Arc<AuthFlow>> {
        self.flows
            .lock()
            .ok()
            .and_then(|mut flows| flows.insert(instance_id.to_owned(), flow))
    }

    pub(super) fn take_matching(&self, instance_id: &str, flow_id: &str) -> Option<Arc<AuthFlow>> {
        let mut flows = self.flows.lock().ok()?;
        if flows.get(instance_id).is_some_and(|f| f.id == flow_id) {
            flows.remove(instance_id)
        } else {
            None
        }
    }

    pub(super) fn take_instance(&self, instance_id: &str) -> Option<Arc<AuthFlow>> {
        self.flows
            .lock()
            .ok()
            .and_then(|mut flows| flows.remove(instance_id))
    }

    pub(super) fn kill_all(&self) {
        let flows: Vec<Arc<AuthFlow>> = match self.flows.lock() {
            Ok(mut flows) => flows.drain().map(|(_, flow)| flow).collect(),
            Err(poisoned) => poisoned
                .into_inner()
                .drain()
                .map(|(_, flow)| flow)
                .collect(),
        };
        for flow in flows {
            flow.kill_sync();
        }
    }
}

impl Drop for AuthFlows {
    fn drop(&mut self) {
        self.kill_all();
    }
}

pub(super) async fn watch_helper_auth(
    flows: Weak<AuthFlows>,
    flow: Arc<AuthFlow>,
    mut inbound: mpsc::UnboundedReceiver<Inbound>,
) {
    while let Some(message) = inbound.recv().await {
        match message {
            Inbound::Record(record) => {
                if let Some(event) = record.get("event")
                    && event.get("type").and_then(Value::as_str) == Some("auth_state")
                    && let Some(raw_state) = event.get("state")
                    && let Ok(mut state) =
                        serde_json::from_value::<ProviderAuthState>(raw_state.clone())
                {
                    if state.flow_id.as_deref() != Some(flow.id.as_str()) {
                        continue;
                    }
                    scrub_auth_state(&mut state);
                    let terminal = is_terminal_auth_phase(&state.phase);
                    flow.publish(state);
                    if terminal {
                        if let Some(flows) = flows.upgrade() {
                            flows.take_matching(flow.instance_id.as_str(), &flow.id);
                        }
                        flow.shutdown_process().await;
                        return;
                    }
                }
            }
            Inbound::Closed(_) => break,
        }
    }
    if !flow.ended() {
        flow.publish(terminal_auth_state(
            &flow.instance_id,
            Some(flow.id.clone()),
            ProviderAuthPhase::Failed,
            "Cursor sign-in failed unexpectedly. Start sign-in again.",
        ));
    }
    if let Some(flows) = flows.upgrade() {
        flows.take_matching(flow.instance_id.as_str(), &flow.id);
    }
    flow.shutdown_process().await;
}

/// The helper's own sign-in message (an `auth_required` event, fixed engine text) written before
/// initialize failed. The reader forwards events in stdout order and resolves the failed call only
/// after them, so it is already queued. A failed start has no event stream, so the host learns
/// that sign-in is needed only from the start failure.
pub(super) fn reported_sign_in(
    inbound: &mut mpsc::UnboundedReceiver<Inbound>,
    redaction: &HelperRedaction,
) -> Option<String> {
    let mut found = None;
    while let Ok(message) = inbound.try_recv() {
        if let Inbound::Record(record) = message
            && let Some(event) = record.get("event")
            && event.get("type").and_then(Value::as_str) == Some("auth_required")
        {
            let text = event
                .get("message")
                .and_then(Value::as_str)
                .map(|text| {
                    redaction
                        .scrub_text(text)
                        .chars()
                        .take(200)
                        .collect::<String>()
                })
                .filter(|text| !text.trim().is_empty())
                .unwrap_or_else(|| "sign-in required".into());
            found = Some(text);
        }
    }
    found
}

pub(super) fn start_error(error: CallError, redaction: &HelperRedaction) -> EngineError {
    match error {
        CallError::Remote(RemoteError { code, message }) => {
            let message = redaction.scrub_text(&message);
            match code.as_deref() {
                Some("unavailable") => EngineError::Unavailable(message),
                _ => EngineError::StartFailed(message),
            }
        }
        CallError::Transport(reason) => {
            // The helper died before answering (usually Node missing a module or a bad entry
            // path). Its stderr is never quoted: it can carry prompts, tokens or launch
            // environment values no scrub reliably recognises, and the host stores reasons.
            EngineError::StartFailed(format!(
                "engine helper exited before answering: {}",
                redaction.scrub_text(&reason)
            ))
        }
        CallError::Timeout(after) => {
            EngineError::StartFailed(format!("engine did not start within {after:?}"))
        }
        CallError::SendRefused => EngineError::NotAllowed(SEND_REFUSED_MEMORY_WITHDRAWN.into()),
        CallError::NotSent(reason) => EngineError::StartFailed(format!(
            "engine helper was not initialized: {}",
            redaction.scrub_text(&reason)
        )),
    }
}
