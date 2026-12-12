//! Cursor CLI sign-in (`browser` + remote/headless `api-key` with verify-before-commit,
//! conditional loopback callback completion, and headless error classification).
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use goat2_contracts::{
    ProviderAuthInteraction, ProviderAuthMethod, ProviderAuthMethodType, ProviderAuthPhase,
    ProviderAuthResponse, ProviderAuthState, ProviderCredentialField, ServerProviderAuthStatus,
};
use goat2_engine_api::headless_auth::classify_headless_auth_error;
use goat2_engine_api::loopback_callback::{
    ListenerOwner, LoopbackCallback, checked_target, deliver_to_owned_listener,
};
use goat2_engine_api::{EngineError, ProviderTarget, SignInEnvironmentStore};
use goat2_engine_sdk::process::ChildProcess;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, BufReader},
    sync::{Mutex, mpsc, oneshot},
};

pub const METHOD_BROWSER: &str = "browser";
pub const METHOD_API_KEY: &str = "api-key";
const CREDENTIALS_INTERACTION_ID: &str = "credentials";
const API_KEY_FIELD: &str = "apiKey";
const CURSOR_API_KEY_ENV: &str = "CURSOR_API_KEY";
const STATUS_VERIFY_TIMEOUT: Duration = Duration::from_secs(15);
const FLOW_TIMEOUT: Duration = Duration::from_secs(300);

enum FlowKind {
    Browser {
        stop: oneshot::Sender<oneshot::Sender<()>>,
        pid: u32,
        callback: Option<LoopbackCallback>,
        completing: Arc<AtomicBool>,
    },
    ApiKey {
        updates: mpsc::UnboundedSender<ProviderAuthState>,
        submitting: Arc<AtomicBool>,
    },
}

struct Flow {
    id: String,
    kind: FlowKind,
}

#[derive(Clone, Default)]
pub struct CursorAuth {
    active: Arc<Mutex<HashMap<String, Flow>>>,
    env_store: Arc<OnceLock<Arc<dyn SignInEnvironmentStore>>>,
}

fn methods() -> Vec<ProviderAuthMethod> {
    vec![
        ProviderAuthMethod {
            id: METHOD_BROWSER.into(),
            name: "Sign in with Cursor".into(),
            description: Some("Sign in in your browser using the Cursor CLI.".into()),
            r#type: ProviderAuthMethodType::Agent,
            account_email: None,
            can_remove: None,
        },
        ProviderAuthMethod {
            id: METHOD_API_KEY.into(),
            name: "Use Cursor API key".into(),
            description: Some(
                "Authenticate with a CURSOR_API_KEY (recommended for remote or headless servers)."
                    .into(),
            ),
            r#type: ProviderAuthMethodType::Credentials,
            account_email: None,
            can_remove: None,
        },
    ]
}

fn state(
    target: &ProviderTarget,
    phase: ProviderAuthPhase,
    flow_id: Option<String>,
    message: &str,
) -> ProviderAuthState {
    ProviderAuthState {
        instance_id: target.instance_id.clone(),
        phase,
        flow_id,
        authorization_url: None,
        expires_at: None,
        message: Some(message.into()),
        methods: Some(methods()),
        interaction: None,
        credential_owner: None,
        loopback_relay: None,
    }
}

/// The same rule the probe reports with: an API key in the instance environment or the host's.
fn api_key(target: &ProviderTarget) -> bool {
    crate::probe::uses_api_key(target)
}

fn key(target: &ProviderTarget) -> String {
    target.instance_id.to_string()
}

/// Asks a flow's task to stop its sign-in process and waits until it has.
async fn stop_flow(flow: Flow) {
    match flow.kind {
        FlowKind::Browser { stop, .. } => {
            let (tx, rx) = oneshot::channel();
            if stop.send(tx).is_ok() {
                let _ = rx.await;
            }
        }
        FlowKind::ApiKey { updates, .. } => {
            drop(updates);
        }
    }
}

/// Verify authentication via `cursor-agent status` (optionally injecting an in-memory candidate
/// `CURSOR_API_KEY` before committing anything to disk).
async fn verify_cursor_status(target: &ProviderTarget, candidate_api_key: Option<&str>) -> bool {
    let Ok(mut launch) = crate::args::instance_command(target, "status") else {
        return false;
    };
    if let Some(key) = candidate_api_key {
        launch
            .env_set
            .retain(|(name, _)| name != CURSOR_API_KEY_ENV);
        launch.env_set.push((CURSOR_API_KEY_ENV.into(), key.into()));
    }
    let Ok(mut child) = ChildProcess::spawn(&launch) else {
        return false;
    };
    let stdout = child.take_stdout();
    let reader = tokio::spawn(async move {
        let mut buf = Vec::new();
        if let Some(out) = stdout {
            let mut limited = out.take(256 * 1024);
            let _ = limited.read_to_end(&mut buf).await;
        }
        String::from_utf8_lossy(&buf).into_owned()
    });
    let exited = tokio::time::timeout(STATUS_VERIFY_TIMEOUT, child.wait()).await;
    let ok = match exited {
        Ok(Ok(status)) => status.success(),
        _ => {
            child.kill_group();
            let _ = child.wait().await;
            false
        }
    };
    let output = reader.await.unwrap_or_default();
    if !ok {
        return false;
    }
    matches!(
        crate::probe::parse_status(&output).0,
        ServerProviderAuthStatus::Authenticated
    )
}

impl CursorAuth {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_environment_store(&self, store: Arc<dyn SignInEnvironmentStore>) {
        let _ = self.env_store.set(store);
    }

    pub fn methods(&self, _target: &ProviderTarget) -> Vec<ProviderAuthMethod> {
        methods()
    }

    pub async fn start(
        &self,
        target: &ProviderTarget,
        method_id: Option<String>,
        updates: mpsc::UnboundedSender<ProviderAuthState>,
    ) -> Result<ProviderAuthState, EngineError> {
        match method_id.as_deref() {
            Some(METHOD_API_KEY) => return self.start_api_key(target, updates).await,
            None | Some(METHOD_BROWSER) => {}
            Some(_) => {
                return Err(EngineError::Unsupported(
                    "The provider did not advertise this sign-in method.".into(),
                ));
            }
        }
        if api_key(target) {
            return Err(EngineError::NotAllowed(
                "Remove CURSOR_API_KEY from this provider's environment before using browser sign-in."
                    .into(),
            ));
        }
        let instance = key(target);
        let mut active = self.active.lock().await;
        if let Some(old) = active.remove(&instance) {
            stop_flow(old).await;
        }
        let mut launch =
            crate::args::instance_command(target, "login").map_err(EngineError::StartFailed)?;
        launch.env_set.push(("NO_OPEN_BROWSER".into(), "1".into()));
        let mut child = ChildProcess::spawn(&launch)
            .map_err(|_| EngineError::StartFailed("Could not start Cursor sign-in.".into()))?;
        let child_pid = child.pid();
        let stdout = child.take_stdout().ok_or_else(|| {
            EngineError::StartFailed("Could not read Cursor sign-in output.".into())
        })?;
        let mut lines = BufReader::new(stdout).lines();
        let url = tokio::time::timeout(Duration::from_secs(30), async {
            while let Ok(Some(line)) = lines.next_line().await {
                if let Some(start) = line.find("https://") {
                    let candidate = line[start..]
                        .split_whitespace()
                        .next()
                        .unwrap_or("")
                        .trim_end_matches([')', ']', ',', '.']);
                    if candidate.len() <= 16384
                        && reqwest::Url::parse(candidate)
                            .is_ok_and(|url| url.scheme() == "https" && url.host_str().is_some())
                    {
                        return Some(candidate.to_owned());
                    }
                }
            }
            None
        })
        .await
        .ok()
        .flatten();
        let Some(url) = url else {
            let stderr = child.stderr_tail();
            child.kill_group();
            let _ = child.wait().await;
            if let Some(guidance) = classify_headless_auth_error(&stderr) {
                return Err(EngineError::StartFailed(format!(
                    "{} You can also sign in with a Cursor API key.",
                    guidance.message
                )));
            }
            return Err(EngineError::StartFailed(
                "Could not obtain the Cursor sign-in URL.".into(),
            ));
        };
        let parsed_cb = if child.pid() != 0
            && goat2_engine_api::loopback_callback::owner_verification_supported()
        {
            goat2_engine_api::loopback_callback::parse_loopback_callback_for_hosts(
                &url,
                &["cursor.com", "cursor.sh"],
                false,
            )
        } else {
            None
        };
        let accepts_callback = parsed_cb.as_ref().map(|_| true);
        let id = uuid::Uuid::new_v4().to_string();
        let mut initial = state(
            target,
            ProviderAuthPhase::Waiting,
            Some(id.clone()),
            "Open the Cursor sign-in page and finish signing in. This page updates automatically.",
        );
        initial.authorization_url = Some(url.clone());
        initial.interaction = Some(Some(ProviderAuthInteraction::Browser {
            id: id.clone(),
            url,
            requires_consent: false,
            accepts_callback,
        }));
        let (stop, mut stopped) = oneshot::channel::<oneshot::Sender<()>>();
        active.insert(
            instance.clone(),
            Flow {
                id: id.clone(),
                kind: FlowKind::Browser {
                    stop,
                    pid: child_pid,
                    callback: parsed_cb,
                    completing: Arc::new(AtomicBool::new(false)),
                },
            },
        );
        let active_flows = self.active.clone();
        let target = target.clone();
        tokio::spawn(async move {
            // Drain output while waiting, so the CLI cannot block on a full pipe.
            let drain =
                tokio::spawn(async move { while let Ok(Some(_)) = lines.next_line().await {} });
            let result = tokio::select! {
                result = child.wait() => Some(result),
                stop = &mut stopped => {
                    child.kill_group();
                    let _ = child.wait().await;
                    let _ = updates.send(state(&target, ProviderAuthPhase::Cancelled, Some(id.clone()), "Cursor sign-in was cancelled."));
                    if let Ok(ack) = stop { let _ = ack.send(()); }
                    None
                }
            };
            drop(stopped);
            drain.abort();
            if let Some(result) = result {
                let stderr = child.stderr_tail();
                let still_current = {
                    let mut flows = active_flows.lock().await;
                    if flows.get(&instance).is_some_and(|flow| flow.id == id) {
                        flows.remove(&instance);
                        true
                    } else {
                        false
                    }
                };
                if still_current {
                    let exited_ok = result.is_ok_and(|status| status.success());
                    let update = if exited_ok {
                        let _ = updates.send(state(
                            &target,
                            ProviderAuthPhase::Verifying,
                            Some(id.clone()),
                            "Verifying Cursor sign-in…",
                        ));
                        if verify_cursor_status(&target, None).await {
                            state(
                                &target,
                                ProviderAuthPhase::Succeeded,
                                Some(id),
                                "Signed in with Cursor.",
                            )
                        } else {
                            state(
                                &target,
                                ProviderAuthPhase::Failed,
                                Some(id),
                                "Cursor exited without confirming authentication. Try signing in again or use a Cursor API key.",
                            )
                        }
                    } else if let Some(guidance) = classify_headless_auth_error(&stderr) {
                        state(
                            &target,
                            ProviderAuthPhase::Failed,
                            Some(id),
                            &format!(
                                "{} You can also sign in with a Cursor API key.",
                                guidance.message
                            ),
                        )
                    } else {
                        state(
                            &target,
                            ProviderAuthPhase::Failed,
                            Some(id),
                            "Cursor sign-in failed. Start sign-in again.",
                        )
                    };
                    let _ = updates.send(update);
                }
            }
        });
        Ok(initial)
    }

    async fn start_api_key(
        &self,
        target: &ProviderTarget,
        updates: mpsc::UnboundedSender<ProviderAuthState>,
    ) -> Result<ProviderAuthState, EngineError> {
        if self.env_store.get().is_none() {
            return Err(EngineError::Unavailable(
                "This GOAT 2 host cannot save sign-in credentials.".into(),
            ));
        }
        if std::env::var_os(CURSOR_API_KEY_ENV).is_some_and(|v| !v.is_empty()) {
            return Err(EngineError::NotAllowed(
                "Remove CURSOR_API_KEY from the host environment before saving a managed key here."
                    .into(),
            ));
        }
        let instance = key(target);
        let mut active = self.active.lock().await;
        if let Some(old) = active.remove(&instance) {
            stop_flow(old).await;
        }
        let id = uuid::Uuid::new_v4().to_string();
        let mut initial = state(
            target,
            ProviderAuthPhase::Waiting,
            Some(id.clone()),
            "Enter your Cursor API key to verify and save it for this provider.",
        );
        initial.interaction = Some(Some(ProviderAuthInteraction::Credentials {
            id: CREDENTIALS_INTERACTION_ID.into(),
            fields: vec![ProviderCredentialField {
                name: API_KEY_FIELD.into(),
                label: "Cursor API key".into(),
                secret: true,
            }],
        }));
        active.insert(
            instance.clone(),
            Flow {
                id: id.clone(),
                kind: FlowKind::ApiKey {
                    updates,
                    submitting: Arc::new(AtomicBool::new(false)),
                },
            },
        );
        // Expire idle prompt after FLOW_TIMEOUT.
        let active_flows = self.active.clone();
        let target_clone = target.clone();
        tokio::spawn(async move {
            tokio::time::sleep(FLOW_TIMEOUT).await;
            let mut flows = active_flows.lock().await;
            if flows.get(&instance).is_some_and(|f| f.id == id)
                && let Some(Flow {
                    kind: FlowKind::ApiKey { updates, .. },
                    ..
                }) = flows.remove(&instance)
            {
                let _ = updates.send(state(
                    &target_clone,
                    ProviderAuthPhase::Failed,
                    Some(id),
                    "Cursor sign-in expired. Start again.",
                ));
            }
        });
        Ok(initial)
    }

    pub async fn respond(
        &self,
        target: &ProviderTarget,
        flow_id: &str,
        interaction_id: &str,
        response: ProviderAuthResponse,
    ) -> Result<ProviderAuthState, EngineError> {
        if interaction_id != CREDENTIALS_INTERACTION_ID {
            return Err(EngineError::Unsupported(
                "This sign-in is not waiting for that answer.".into(),
            ));
        }
        let ProviderAuthResponse::Credentials { values } = response else {
            return Err(EngineError::Unsupported(
                "This sign-in takes credentials only.".into(),
            ));
        };
        let secret = values
            .get(API_KEY_FIELD)
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                EngineError::Unavailable("Enter a Cursor API key to continue.".into())
            })?;
        if secret.chars().count() < 6 {
            return Err(EngineError::Unavailable(
                "The Cursor API key is too short to be valid.".into(),
            ));
        }
        let Some(store) = self.env_store.get() else {
            return Err(EngineError::Unavailable(
                "This GOAT 2 host cannot save sign-in credentials.".into(),
            ));
        };
        let instance = key(target);
        let updates = {
            let active = self.active.lock().await;
            let Some(flow) = active.get(&instance).filter(|f| f.id == flow_id) else {
                return Err(EngineError::Unavailable(
                    "This sign-in is no longer active in this client.".into(),
                ));
            };
            let FlowKind::ApiKey {
                updates,
                submitting,
            } = &flow.kind
            else {
                return Err(EngineError::Unsupported(
                    "This sign-in method does not take credentials.".into(),
                ));
            };
            if submitting
                .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                .is_err()
            {
                return Err(EngineError::Unavailable(
                    "Cursor credentials are already being verified.".into(),
                ));
            }
            updates.clone()
        };
        let _ = updates.send(state(
            target,
            ProviderAuthPhase::Verifying,
            Some(flow_id.to_owned()),
            "Verifying Cursor API key…",
        ));
        // Verify in-memory BEFORE committing to provider-secrets.json (P1-4).
        let verified = verify_cursor_status(target, Some(&secret)).await;
        let end = if !verified {
            drop(secret);
            state(
                target,
                ProviderAuthPhase::Failed,
                Some(flow_id.to_owned()),
                "Cursor rejected that API key. Check the key and try again.",
            )
        } else {
            let mut map = BTreeMap::new();
            map.insert(CURSOR_API_KEY_ENV.to_owned(), secret);
            match store.store(target.instance_id.as_str(), map) {
                Ok(()) => state(
                    target,
                    ProviderAuthPhase::Succeeded,
                    Some(flow_id.to_owned()),
                    "Signed in with Cursor API key.",
                ),
                Err(msg) => state(
                    target,
                    ProviderAuthPhase::Failed,
                    Some(flow_id.to_owned()),
                    &msg,
                ),
            }
        };
        let mut active = self.active.lock().await;
        if active.get(&instance).is_some_and(|f| f.id == flow_id) {
            active.remove(&instance);
        }
        let _ = updates.send(end.clone());
        Ok(end)
    }

    pub async fn complete(
        &self,
        target: &ProviderTarget,
        flow_id: &str,
        callback_url: &str,
    ) -> Result<ProviderAuthState, EngineError> {
        let instance = key(target);
        let (cb, pid, completing) = {
            let active = self.active.lock().await;
            let Some(flow) = active.get(&instance).filter(|f| f.id == flow_id) else {
                return Err(EngineError::Unavailable(
                    "This sign-in is no longer active in this client.".into(),
                ));
            };
            let FlowKind::Browser {
                pid,
                callback,
                completing,
                ..
            } = &flow.kind
            else {
                return Err(EngineError::Unsupported(
                    "This sign-in method does not accept a browser callback URL.".into(),
                ));
            };
            let Some(cb) = callback.clone() else {
                return Err(EngineError::Unavailable(
                    "This Cursor sign-in does not wait on a local loopback callback.".into(),
                ));
            };
            if completing
                .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                .is_err()
            {
                return Err(EngineError::Unavailable(
                    "A callback is already being delivered for this sign-in.".into(),
                ));
            }
            (cb, *pid, Arc::clone(completing))
        };
        let Some(req_target) = checked_target(callback_url, &cb) else {
            completing.store(false, Ordering::SeqCst);
            return Err(EngineError::Unavailable(
                "That address does not belong to this Cursor sign-in.".into(),
            ));
        };
        if deliver_to_owned_listener(
            &cb,
            &req_target,
            ListenerOwner {
                pid,
                pgid: (pid != 0).then_some(pid),
            },
        )
        .await
        .is_err()
        {
            completing.store(false, Ordering::SeqCst);
            return Err(EngineError::Unavailable(
                "GOAT could not reach Cursor's local sign-in listener. Try again or use a Cursor API key."
                    .into(),
            ));
        }
        Ok(state(
            target,
            ProviderAuthPhase::Verifying,
            Some(flow_id.to_owned()),
            "Verifying Cursor sign-in…",
        ))
    }

    pub async fn cancel(
        &self,
        target: &ProviderTarget,
        flow_id: &str,
    ) -> Result<ProviderAuthState, EngineError> {
        let mut active = self.active.lock().await;
        let instance = key(target);
        if active.get(&instance).is_none_or(|flow| flow.id != flow_id) {
            return Err(EngineError::Unavailable(
                "This sign-in is no longer active in this client.".into(),
            ));
        }
        if let Some(flow) = active.remove(&instance) {
            let is_api_key = matches!(flow.kind, FlowKind::ApiKey { .. });
            if is_api_key && let FlowKind::ApiKey { updates, .. } = flow.kind {
                let _ = updates.send(state(
                    target,
                    ProviderAuthPhase::Cancelled,
                    Some(flow_id.into()),
                    "Cursor sign-in was cancelled.",
                ));
            } else {
                stop_flow(flow).await;
            }
        }
        Ok(state(
            target,
            ProviderAuthPhase::Cancelled,
            Some(flow_id.into()),
            "Cursor sign-in was cancelled.",
        ))
    }

    pub async fn logout(&self, target: &ProviderTarget) -> Result<ProviderAuthState, EngineError> {
        self.logout_with(target, None).await
    }

    /// [Self::logout] that removes GOAT's managed `CURSOR_API_KEY` (when created by GOAT's
    /// `api-key` sign-in) and GOAT's stored browser sign-in under `data_dir` (`crate::stored_sign_in`),
    /// while refusing to touch a user-configured or host-environment `CURSOR_API_KEY`.
    pub async fn logout_with(
        &self,
        target: &ProviderTarget,
        data_dir: Option<&std::path::Path>,
    ) -> Result<ProviderAuthState, EngineError> {
        let mut active = self.active.lock().await;
        if let Some(flow) = active.remove(&key(target)) {
            stop_flow(flow).await;
        }
        drop(active);

        let forgotten = match self.env_store.get() {
            Some(store) => store
                .forget(target.instance_id.as_str())
                .map_err(EngineError::Unavailable)?,
            None => Vec::new(),
        };
        let forgot_managed_key = forgotten.iter().any(|n| n == CURSOR_API_KEY_ENV);
        if !forgot_managed_key && api_key(target) {
            return Err(EngineError::NotAllowed(
                "Remove CURSOR_API_KEY from this provider's environment to disconnect it.".into(),
            ));
        }
        if let Some(path) = crate::stored_sign_in::path(data_dir, target) {
            crate::stored_sign_in::clear(&path).map_err(|_| {
                EngineError::Transport("Could not clear the Cursor sign-in. Try again.".into())
            })?;
        }
        let launch =
            crate::args::instance_command(target, "logout").map_err(EngineError::StartFailed)?;
        let mut child = ChildProcess::spawn(&launch)
            .map_err(|_| EngineError::StartFailed("Could not start Cursor sign-out.".into()))?;
        let stdout = child.take_stdout();
        let drain = tokio::spawn(async move {
            if let Some(mut stdout) = stdout {
                let _ = tokio::io::copy(&mut stdout, &mut tokio::io::sink()).await;
            }
        });
        let result = tokio::time::timeout(Duration::from_secs(30), child.wait()).await;
        if result.is_err() {
            child.kill_group();
            let _ = child.wait().await;
        }
        drain.abort();
        if !forgot_managed_key && !matches!(result, Ok(Ok(status)) if status.success()) {
            return Err(EngineError::Transport(
                "Could not clear the Cursor sign-in. Try again.".into(),
            ));
        }
        Ok(state(
            target,
            ProviderAuthPhase::Idle,
            None,
            "Signed out of Cursor.",
        ))
    }
}

#[cfg(test)]
#[path = "auth_tests.rs"]
mod tests;
