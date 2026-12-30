//! Multi-step sign-in flow state machine ([SignInFlows] and [FlowHandle]), ported from GOAT v1
//! `packages/provider-core/src/server/providerAuthFlow.ts`.

use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::sync::{Arc, Mutex};

use goat2_contracts::{
    CredentialOwner, ProviderAuthInteraction, ProviderAuthMethod, ProviderAuthPhase,
    ProviderAuthResponse, ProviderAuthState, ProviderCredentialField, ProviderInstanceId,
};
use goat2_engine_api::EngineError;
use tokio::sync::{mpsc, oneshot};

use crate::engine::UrlAuthHandler;

use super::redaction::{Secrets, redact};
#[cfg(any(unix, windows))]
use super::terminal::{LoginTerminal, TERMINAL_INTERACTION_ID};
use super::{
    CANCELLED, ENTER_VALUES, EXPIRED, INTERACTION_GONE, NOT_ACTIVE, RESPONSE_IN_PROGRESS,
    SIGN_IN_TIMEOUT, STARTING, SUCCEEDED, VERIFYING, WAITING,
};

/// What a running sign-in waits for from the person.
enum Waiting {
    Browser {
        id: String,
        answer: oneshot::Sender<bool>,
    },
    Credentials {
        id: String,
        fields: Vec<String>,
        answer: oneshot::Sender<BTreeMap<String, String>>,
    },
    #[cfg(any(unix, windows))]
    Terminal {
        id: String,
        terminal: Arc<LoginTerminal>,
    },
}

struct Flow {
    id: String,
    state: ProviderAuthState,
    updates: mpsc::UnboundedSender<ProviderAuthState>,
    task: Option<tokio::task::AbortHandle>,
    waiting: Option<Waiting>,
    /// Values the person gave: never in a state or message (replaced if an agent echoes one).
    secrets: Vec<String>,
    /// Terminal interaction kept on a failed flow (`retainFailureOutput: true`, v1 auth.ts:224).
    retained_interaction: Option<ProviderAuthInteraction>,
    /// Loopback callback target and owning child PID/pgid when the sign-in flow emitted an
    /// OAuth URL with a loopback `redirect_uri` + `state` (enables manual paste and home-host
    /// automatic loopback relay with zero-TOCTOU socket ownership verification).
    callback: Option<(
        goat2_engine_api::loopback_callback::LoopbackCallback,
        goat2_engine_api::loopback_callback::ListenerOwner,
    )>,
    /// Guards against concurrent callback delivery on this flow.
    completing: bool,
}

impl Flow {
    /// Abort the flow's background task, kill any active sign-in terminal, emit a cancelled
    /// state, and return that terminal state.
    fn abort_cancelled(self) -> ProviderAuthState {
        if let Some(task) = self.task {
            task.abort();
        }
        #[cfg(any(unix, windows))]
        if let Some(Waiting::Terminal { terminal, .. }) = self.waiting {
            terminal.kill();
        }
        let state = cancelled(&self.state);
        let _ = self.updates.send(state.clone());
        state
    }
}

/// The sign-in flows of one driver's instances (v1 `ProviderAuthFlow`, one per instance). Kept
/// on the factory, so a flow outlives the command that started it.
#[derive(Default)]
pub struct SignInFlows {
    flows: Mutex<HashMap<String, Flow>>,
}

/// A running flow, as its work sees it: interactions and phase changes for that flow only.
#[derive(Clone)]
pub struct FlowHandle {
    flows: Arc<SignInFlows>,
    instance_id: String,
    flow_id: String,
}

impl SignInFlows {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Flow>> {
        self.flows.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn take_flow(&self, instance_id: &str, flow_id: &str) -> Option<Flow> {
        let mut flows = self.lock();
        if flows.get(instance_id).is_some_and(|f| f.id == flow_id) {
            flows.remove(instance_id)
        } else {
            None
        }
    }

    /// The instance's running flow, if any.
    pub fn current(&self, instance_id: &str) -> Option<ProviderAuthState> {
        self.lock().get(instance_id).map(|f| f.state.clone())
    }

    /// v1 `start` (providerAuthFlow.ts:264-396): a new flow for the instance (a running one ends
    /// cancelled first), `starting` returned, the rest on `updates` until a terminal phase, which
    /// drops the sender. `work` runs within [SIGN_IN_TIMEOUT].
    pub fn start<F, Fut>(
        self: &Arc<Self>,
        instance_id: &ProviderInstanceId,
        methods: Vec<ProviderAuthMethod>,
        updates: mpsc::UnboundedSender<ProviderAuthState>,
        work: F,
    ) -> ProviderAuthState
    where
        F: FnOnce(FlowHandle) -> Fut + Send + 'static,
        Fut: Future<Output = Result<(), String>> + Send + 'static,
    {
        self.start_with_owner(instance_id, methods, None, updates, work)
    }

    /// [Self::start] with an explicit `credential_owner` on the published states.
    pub fn start_with_owner<F, Fut>(
        self: &Arc<Self>,
        instance_id: &ProviderInstanceId,
        methods: Vec<ProviderAuthMethod>,
        credential_owner: Option<CredentialOwner>,
        updates: mpsc::UnboundedSender<ProviderAuthState>,
        work: F,
    ) -> ProviderAuthState
    where
        F: FnOnce(FlowHandle) -> Fut + Send + 'static,
        Fut: Future<Output = Result<(), String>> + Send + 'static,
    {
        let flow_id = uuid::Uuid::new_v4().to_string();
        let expires = crate::items::rfc3339_ms(
            crate::items::now_ms() + i64::try_from(SIGN_IN_TIMEOUT.as_millis()).unwrap_or(0),
        );
        let state = ProviderAuthState {
            instance_id: instance_id.clone(),
            phase: ProviderAuthPhase::Starting,
            flow_id: Some(flow_id.clone()),
            authorization_url: None,
            expires_at: Some(expires),
            message: Some(STARTING.into()),
            methods: Some(methods),
            interaction: Some(None),
            credential_owner,
            loopback_relay: None,
            failure: None,
        };
        let key = instance_id.as_str().to_owned();
        self.end(&key);
        let handle = FlowHandle {
            flows: Arc::clone(self),
            instance_id: key.clone(),
            flow_id: flow_id.clone(),
        };
        // Registered before the work starts, so its first update finds the flow.
        let mut flows = self.lock();
        flows.insert(
            key.clone(),
            Flow {
                id: flow_id,
                state: state.clone(),
                updates,
                task: None,
                waiting: None,
                secrets: Vec::new(),
                retained_interaction: None,
                callback: None,
                completing: false,
            },
        );
        let finishing = handle.clone();
        let task = tokio::spawn(async move {
            let result = match tokio::time::timeout(SIGN_IN_TIMEOUT, work(handle)).await {
                Ok(result) => result,
                Err(_) => Err(EXPIRED.to_owned()),
            };
            finishing.finish(result);
        });
        if let Some(flow) = flows.get_mut(&key) {
            flow.task = Some(task.abort_handle());
        }
        state
    }

    /// v1 `respond` (providerAuthFlow.ts:398-446): answer the interaction the flow waits for. A
    /// stale flow, another interaction or an incomplete answer is refused; the flow keeps waiting.
    pub fn respond(
        &self,
        instance_id: &str,
        flow_id: &str,
        interaction_id: &str,
        response: ProviderAuthResponse,
    ) -> Result<ProviderAuthState, EngineError> {
        let refuse = |m: &str| Err(EngineError::Unavailable(m.into()));
        let mut flows = self.lock();
        let Some(flow) = flows.get_mut(instance_id).filter(|f| f.id == flow_id) else {
            return refuse(NOT_ACTIVE);
        };
        match (flow.waiting.take(), response) {
            (Some(Waiting::Browser { id, answer }), ProviderAuthResponse::Browser { action })
                if id == interaction_id =>
            {
                let _ = answer.send(action == goat2_contracts::ProviderAuthBrowserAction::Accept);
                Ok(flow.state.clone())
            }
            (
                Some(Waiting::Credentials { id, fields, answer }),
                ProviderAuthResponse::Credentials { values },
            ) if id == interaction_id => {
                let complete = values.len() == fields.len()
                    && fields.iter().all(|name| {
                        values.get(name).is_some_and(|v| {
                            !v.trim().is_empty() && v.encode_utf16().count() <= 16384
                        })
                    });
                if !complete {
                    flow.waiting = Some(Waiting::Credentials { id, fields, answer });
                    return refuse(ENTER_VALUES);
                }
                flow.secrets.extend(values.values().cloned());
                if answer.send(values).is_err() {
                    return refuse(NOT_ACTIVE);
                }
                flow.state = verifying_state(&flow.state, VERIFYING);
                let _ = flow.updates.send(flow.state.clone());
                Ok(flow.state.clone())
            }
            #[cfg(any(unix, windows))]
            (
                Some(Waiting::Terminal { id, terminal }),
                ProviderAuthResponse::Terminal { data, size },
            ) if id == interaction_id => {
                let handle = Arc::clone(&terminal);
                let state = flow.state.clone();
                flow.waiting = Some(Waiting::Terminal { id, terminal });
                // Release the flows lock before writing to the PTY so a slow child cannot stall
                // other instances' sign-in flows.
                drop(flows);
                let unavailable = || {
                    EngineError::Unavailable(
                        "The provider sign-in terminal is no longer available.".into(),
                    )
                };
                if let Some(size) = size {
                    handle
                        .resize(size.cols, size.rows)
                        .map_err(|_| unavailable())?;
                }
                if !data.is_empty() {
                    let at = match &state.interaction {
                        Some(Some(ProviderAuthInteraction::Terminal { output_offset, .. })) => {
                            output_offset.unwrap_or(0)
                        }
                        _ => 0,
                    };
                    handle.remember_typed(&data, at);
                    handle.write(data.as_bytes()).map_err(|_| unavailable())?;
                }
                Ok(state)
            }
            (Some(waiting), _) => {
                flow.waiting = Some(waiting);
                refuse(INTERACTION_GONE)
            }
            (None, _) => refuse(if flow.state.phase == ProviderAuthPhase::Verifying {
                RESPONSE_IN_PROGRESS
            } else {
                INTERACTION_GONE
            }),
        }
    }

    /// Deliver a validated loopback OAuth callback URL to the running flow's verified child
    /// listener (`deliver_to_owned_listener`, zero-TOCTOU socket ownership check).
    pub async fn complete(
        &self,
        instance_id: &str,
        flow_id: &str,
        callback_url: &str,
    ) -> Result<ProviderAuthState, EngineError> {
        let refuse = |m: &str| Err(EngineError::Unavailable(m.into()));
        let (cb, owner, request_target) = {
            let mut flows = self.lock();
            let Some(flow) = flows.get_mut(instance_id).filter(|f| f.id == flow_id) else {
                return refuse(NOT_ACTIVE);
            };
            let Some((cb, owner)) = flow.callback.clone() else {
                return refuse("This sign-in flow is not waiting for a browser callback URL.");
            };
            if flow.completing {
                return refuse(RESPONSE_IN_PROGRESS);
            }
            let Some(request_target) =
                goat2_engine_api::loopback_callback::checked_target(callback_url, &cb)
            else {
                return refuse("That address does not belong to this sign-in flow.");
            };
            flow.completing = true;
            (cb, owner, request_target)
        };
        if goat2_engine_api::loopback_callback::deliver_to_owned_listener(
            &cb,
            &request_target,
            owner,
        )
        .await
        .is_err()
        {
            if let Some(flow) = self.lock().get_mut(instance_id).filter(|f| f.id == flow_id) {
                flow.completing = false;
            }
            return refuse(
                "GOAT could not reach the provider's local sign-in listener. Try again.",
            );
        }
        let mut flows = self.lock();
        if let Some(flow) = flows.get_mut(instance_id).filter(|f| f.id == flow_id) {
            flow.state = verifying_state(&flow.state, VERIFYING);
            let _ = flow.updates.send(flow.state.clone());
            return Ok(flow.state.clone());
        }
        refuse(NOT_ACTIVE)
    }

    /// v1 `cancel` (providerAuthFlow.ts:467-487): the flow stops and its stream ends cancelled.
    pub fn cancel(
        &self,
        instance_id: &str,
        flow_id: &str,
    ) -> Result<ProviderAuthState, EngineError> {
        let Some(flow) = self.take_flow(instance_id, flow_id) else {
            return Err(EngineError::Unavailable(NOT_ACTIVE.into()));
        };
        Ok(flow.abort_cancelled())
    }

    /// End the instance's running flow, cancelled (v1 logout, providerAuthFlow.ts:488-505).
    pub fn end(&self, instance_id: &str) {
        // Release the flows lock before aborting work or killing a terminal (in Rust 2024, an
        // inline `if let Some(flow) = self.lock().remove(..)` would hold the guard across the body).
        let flow = self.lock().remove(instance_id);
        if let Some(flow) = flow {
            flow.abort_cancelled();
        }
    }
}

fn cancelled(state: &ProviderAuthState) -> ProviderAuthState {
    ProviderAuthState {
        phase: ProviderAuthPhase::Cancelled,
        authorization_url: None,
        expires_at: None,
        message: Some(CANCELLED.into()),
        interaction: Some(None),
        ..state.clone()
    }
}

fn verifying_state(state: &ProviderAuthState, message: impl Into<String>) -> ProviderAuthState {
    ProviderAuthState {
        phase: ProviderAuthPhase::Verifying,
        authorization_url: None,
        message: Some(message.into()),
        interaction: Some(None),
        ..state.clone()
    }
}

impl FlowHandle {
    /// Change the flow's state if it is still the instance's flow, and send it.
    fn publish(&self, change: impl FnOnce(&mut Flow)) -> bool {
        let mut flows = self.flows.lock();
        let Some(flow) = flows
            .get_mut(&self.instance_id)
            .filter(|f| f.id == self.flow_id)
        else {
            return false;
        };
        change(flow);
        let _ = flow.updates.send(flow.state.clone());
        true
    }

    /// v1 providerAuthFlow.ts:301-302: the methods the agent advertised, read by the flow's work.
    pub fn methods(&self, methods: Vec<ProviderAuthMethod>) {
        self.publish(|flow| flow.state.methods = Some(methods));
    }

    /// GOAT 2 addition (P2-B sign-in fix round): a sign-in link the agent printed while
    /// `authenticate` runs. The flow waits with it as `authorizationUrl` (the UI opens it) and
    /// the device code, if any, in the message; the agent finishes the sign-in by itself. Left
    /// alone while the flow waits on an interaction or checks the session.
    pub fn sign_in_link(&self, url: &str, code: Option<&str>) {
        self.sign_in_link_with_owner(url, code, None);
    }

    /// [Self::sign_in_link] with an optional owning child PID/pgid: when `code` is absent and
    /// `url` carries a loopback OAuth `redirect_uri` + `state` with an owning child, emits a
    /// `Browser` interaction with `accepts_callback: Some(true)` and registers the callback for
    /// `SignInFlows::complete`.
    pub fn sign_in_link_with_owner(
        &self,
        url: &str,
        code: Option<&str>,
        owner: Option<goat2_engine_api::loopback_callback::ListenerOwner>,
    ) {
        let mut flows = self.flows.lock();
        let Some(flow) = flows.get_mut(&self.instance_id).filter(|f| {
            f.id == self.flow_id
                && f.waiting.is_none()
                && matches!(
                    f.state.phase,
                    ProviderAuthPhase::Starting | ProviderAuthPhase::Waiting
                )
        }) else {
            return;
        };
        let parsed_cb = if code.is_none()
            && goat2_engine_api::loopback_callback::owner_verification_supported()
        {
            owner.and_then(|owner| {
                goat2_engine_api::loopback_callback::parse_loopback_callback(url, false)
                    .map(|cb| (cb, owner))
            })
        } else {
            None
        };
        let interaction = if let Some((cb, owner)) = parsed_cb {
            flow.callback = Some((cb, owner));
            Some(Some(ProviderAuthInteraction::Browser {
                id: flow.id.clone(),
                url: url.to_owned(),
                requires_consent: false,
                accepts_callback: Some(true),
            }))
        } else {
            Some(None)
        };
        flow.state = ProviderAuthState {
            phase: ProviderAuthPhase::Waiting,
            authorization_url: Some(url.to_owned()),
            message: Some(match code {
                Some(code) => format!("Enter code {code} on the sign-in page."),
                None => WAITING.to_owned(),
            }),
            interaction,
            ..flow.state.clone()
        };
        let _ = flow.updates.send(flow.state.clone());
    }

    /// v1 `context.verifying` (providerAuthFlow.ts:335-344). Sent once.
    pub fn verifying(&self) {
        let mut flows = self.flows.lock();
        if let Some(flow) = flows
            .get_mut(&self.instance_id)
            .filter(|f| f.id == self.flow_id && f.state.phase != ProviderAuthPhase::Verifying)
        {
            flow.waiting = None;
            flow.state = verifying_state(&flow.state, VERIFYING);
            let _ = flow.updates.send(flow.state.clone());
        }
    }

    /// v1 `setInteraction` (providerAuthFlow.ts:318-331) for a URL sign-in (auth.ts:251-276):
    /// `waiting` with a browser interaction that needs the person's consent; the agent hears it.
    pub fn url_auth(&self) -> UrlAuthHandler {
        let handle = self.clone();
        Arc::new(move |action| {
            let (tx, rx) = oneshot::channel();
            let shown = handle.publish(|flow| {
                flow.waiting = Some(Waiting::Browser {
                    id: action.elicitation_id.clone(),
                    answer: tx,
                });
                flow.state = ProviderAuthState {
                    phase: ProviderAuthPhase::Waiting,
                    authorization_url: Some(action.url.clone()),
                    message: Some(WAITING.into()),
                    interaction: Some(Some(ProviderAuthInteraction::Browser {
                        id: action.elicitation_id.clone(),
                        url: action.url.clone(),
                        requires_consent: true,
                        accepts_callback: None,
                    })),
                    ..flow.state.clone()
                };
            });
            Box::pin(async move { shown && rx.await.unwrap_or(false) })
        })
    }

    async fn await_credentials(
        &self,
        id: String,
        authorization_url: Option<String>,
        message: String,
        fields: Vec<ProviderCredentialField>,
    ) -> Result<BTreeMap<String, String>, String> {
        let (tx, rx) = oneshot::channel();
        let field_names: Vec<String> = fields.iter().map(|f| f.name.clone()).collect();
        let shown = self.publish(|flow| {
            flow.waiting = Some(Waiting::Credentials {
                id: id.clone(),
                fields: field_names,
                answer: tx,
            });
            flow.state = ProviderAuthState {
                phase: ProviderAuthPhase::Waiting,
                authorization_url,
                message: Some(message),
                interaction: Some(Some(ProviderAuthInteraction::Credentials { id, fields })),
                ..flow.state.clone()
            };
        });
        if !shown {
            return Err(NOT_ACTIVE.to_owned());
        }
        rx.await.map_err(|_| NOT_ACTIVE.to_owned())
    }

    /// `waiting` with a credentials interaction for `names` (secret fields); the answer arrives
    /// through [SignInFlows::respond].
    pub async fn ask_credentials(
        &self,
        names: &[String],
    ) -> Result<BTreeMap<String, String>, String> {
        let id = format!("{}:credentials", self.flow_id);
        let fields = names
            .iter()
            .map(|name| ProviderCredentialField {
                name: name.clone(),
                label: name.clone(),
                secret: true,
            })
            .collect();
        self.ask_credentials_with(&id, fields).await
    }

    /// `waiting` with a custom credentials interaction id and field list (used by Grok `api-key`).
    pub async fn ask_credentials_with(
        &self,
        id: &str,
        fields: Vec<ProviderCredentialField>,
    ) -> Result<BTreeMap<String, String>, String> {
        self.await_credentials(id.to_owned(), None, WAITING.to_owned(), fields)
            .await
    }

    /// Enter `waiting` with a live PTY/ConPTY terminal interaction (`providerLoginTerminal.ts`).
    #[cfg(any(unix, windows))]
    pub(super) fn set_terminal_waiting(&self, terminal: Arc<LoginTerminal>) -> bool {
        self.publish(|flow| {
            flow.waiting = Some(Waiting::Terminal {
                id: TERMINAL_INTERACTION_ID.to_owned(),
                terminal,
            });
            flow.state = ProviderAuthState {
                phase: ProviderAuthPhase::Waiting,
                authorization_url: None,
                message: Some(WAITING.into()),
                interaction: Some(Some(ProviderAuthInteraction::Terminal {
                    id: TERMINAL_INTERACTION_ID.to_owned(),
                    output: String::new(),
                    output_offset: Some(0),
                    accepts_callback: None,
                })),
                ..flow.state.clone()
            };
        })
    }

    /// Publish updated terminal output and optional login URL while waiting on the PTY.
    #[cfg(any(unix, windows))]
    pub(super) fn update_terminal_output(
        &self,
        output: String,
        offset: u64,
        auth_url: Option<String>,
    ) {
        let mut flows = self.flows.lock();
        let Some(flow) = flows
            .get_mut(&self.instance_id)
            .filter(|f| f.id == self.flow_id && f.state.phase == ProviderAuthPhase::Waiting)
        else {
            return;
        };
        let mut term_accepts = match &flow.state.interaction {
            Some(Some(ProviderAuthInteraction::Terminal {
                accepts_callback, ..
            })) => *accepts_callback,
            _ => None,
        };
        if flow.state.authorization_url.is_none()
            && let Some(url) = auth_url
        {
            flow.state.authorization_url = Some(url.clone());
            if goat2_engine_api::loopback_callback::owner_verification_supported()
                && let Some(cb) =
                    goat2_engine_api::loopback_callback::parse_loopback_callback(&url, false)
                && let Some(Waiting::Terminal { terminal, .. }) = &flow.waiting
                && terminal.pid() != 0
            {
                let pid = terminal.pid();
                flow.callback = Some((
                    cb,
                    goat2_engine_api::loopback_callback::ListenerOwner {
                        pid,
                        pgid: Some(pid),
                    },
                ));
                term_accepts = Some(true);
            }
        }
        flow.state.interaction = Some(Some(ProviderAuthInteraction::Terminal {
            id: TERMINAL_INTERACTION_ID.to_owned(),
            output,
            output_offset: Some(offset),
            accepts_callback: term_accepts,
        }));
        let _ = flow.updates.send(flow.state.clone());
    }

    #[cfg(any(unix, windows))]
    pub(super) fn clear_terminal_waiting(&self) {
        let mut flows = self.flows.lock();
        if let Some(flow) = flows
            .get_mut(&self.instance_id)
            .filter(|f| f.id == self.flow_id)
        {
            flow.waiting = None;
        }
    }

    #[cfg(any(unix, windows))]
    pub(super) fn retain_terminal_output(&self, output: String, offset: u64) {
        let mut flows = self.flows.lock();
        if let Some(flow) = flows
            .get_mut(&self.instance_id)
            .filter(|f| f.id == self.flow_id)
        {
            flow.retained_interaction = Some(ProviderAuthInteraction::Terminal {
                id: TERMINAL_INTERACTION_ID.to_owned(),
                output,
                output_offset: Some(offset),
                accepts_callback: None,
            });
        }
    }

    #[cfg(any(unix, windows))]
    pub(super) fn retain_current_terminal_output(&self) {
        let mut flows = self.flows.lock();
        if let Some(flow) = flows
            .get_mut(&self.instance_id)
            .filter(|f| f.id == self.flow_id)
            && let Some(Some(interaction @ ProviderAuthInteraction::Terminal { .. })) =
                &flow.state.interaction
        {
            flow.retained_interaction = Some(interaction.clone());
        }
    }

    /// v1 Antigravity code login (AntigravityAuth.ts:410-434, 553-583, 676-690): `waiting` with
    /// the Google link as `authorizationUrl`, `message`, and one plain field `name` (labelled
    /// `label`) whose interaction id is the flow id; the answer arrives through
    /// [SignInFlows::respond].
    pub async fn ask_code(
        &self,
        url: &str,
        message: &str,
        name: &str,
        label: &str,
    ) -> Result<String, String> {
        let mut values = self
            .await_credentials(
                self.flow_id.clone(),
                Some(url.to_owned()),
                message.to_owned(),
                vec![ProviderCredentialField {
                    name: name.to_owned(),
                    label: label.to_owned(),
                    secret: false,
                }],
            )
            .await?;
        Ok(values.remove(name).unwrap_or_default())
    }

    /// `verifying` with this message (v1 Antigravity "Waiting for Google to finish sign-in.").
    pub fn verifying_with(&self, message: &str) {
        self.publish(|flow| {
            flow.waiting = None;
            flow.state = verifying_state(&flow.state, message);
        });
    }

    /// The flow's last state: succeeded, or failed with the detail (secrets replaced). The flow
    /// is removed, so its sender drops (v1 providerAuthFlow.ts:360-391).
    fn finish(&self, result: Result<(), String>) {
        let Some(mut flow) = self.flows.take_flow(&self.instance_id, &self.flow_id) else {
            return;
        };
        #[cfg(any(unix, windows))]
        if let Some(Waiting::Terminal { terminal, .. }) = flow.waiting.take() {
            terminal.kill();
        }
        let (phase, message, interaction) = match result {
            Ok(()) => (
                ProviderAuthPhase::Succeeded,
                SUCCEEDED.to_owned(),
                Some(None),
            ),
            Err(detail) => (
                ProviderAuthPhase::Failed,
                redact(detail, &{
                    let mut secrets = Secrets::default();
                    secrets.add_given(flow.secrets.iter().cloned());
                    secrets
                }),
                Some(flow.retained_interaction),
            ),
        };
        let _ = flow.updates.send(ProviderAuthState {
            phase,
            authorization_url: None,
            expires_at: None,
            message: Some(message),
            interaction,
            ..flow.state.clone()
        });
    }
}
