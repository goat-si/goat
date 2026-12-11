//! Cursor CLI sign-in. Method and messages mirror apps/engine-helper/src/engines/cursor/auth.ts:12-24, 158-176, 244-295.
use goat2_contracts::{
    ProviderAuthInteraction, ProviderAuthMethod, ProviderAuthMethodType, ProviderAuthPhase,
    ProviderAuthState,
};
use goat2_engine_api::{EngineError, ProviderTarget};
use goat2_engine_sdk::process::ChildProcess;
use std::{collections::HashMap, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    sync::{Mutex, mpsc, oneshot},
};

struct Flow {
    id: String,
    stop: oneshot::Sender<oneshot::Sender<()>>,
}
#[derive(Clone, Default)]
pub struct CursorAuth {
    active: Arc<Mutex<HashMap<String, Flow>>>,
}

fn methods() -> Vec<ProviderAuthMethod> {
    vec![ProviderAuthMethod {
        id: "browser".into(),
        name: "Sign in with Cursor".into(),
        description: None,
        r#type: ProviderAuthMethodType::Agent,
        account_email: None,
        can_remove: None,
    }]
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
    let (tx, rx) = oneshot::channel();
    if flow.stop.send(tx).is_ok() {
        let _ = rx.await;
    }
}

impl CursorAuth {
    pub fn new() -> Self {
        Self::default()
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
        if method_id.as_deref().is_some_and(|id| id != "browser") {
            return Err(EngineError::Unsupported(
                "The provider did not advertise this sign-in method.".into(),
            ));
        }
        if api_key(target) {
            return Err(EngineError::NotAllowed("Remove CURSOR_API_KEY from this provider's environment before using browser sign-in.".into()));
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
            child.kill_group();
            let _ = child.wait().await;
            return Err(EngineError::StartFailed(
                "Could not obtain the Cursor sign-in URL.".into(),
            ));
        };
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
            accepts_callback: None,
        }));
        let (stop, mut stopped) = oneshot::channel::<oneshot::Sender<()>>();
        active.insert(
            instance.clone(),
            Flow {
                id: id.clone(),
                stop,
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
                stop = &mut stopped => { child.kill_group(); let _ = child.wait().await; let _ = updates.send(state(&target, ProviderAuthPhase::Cancelled, Some(id.clone()), "Cursor sign-in was cancelled.")); if let Ok(ack) = stop { let _ = ack.send(()); } None }
            };
            // Close the stop channel before waiting for the flow table: a cancel, replacement or
            // sign-out that holds the table and stops this flow now returns at once instead of
            // waiting for an answer this task can only give after it gets the table.
            drop(stopped);
            drain.abort();
            if let Some(result) = result {
                let mut flows = active_flows.lock().await;
                if flows.get(&instance).is_some_and(|flow| flow.id == id) {
                    flows.remove(&instance);
                    let ok = result.is_ok_and(|status| status.success());
                    let update = if ok {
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
                            "Cursor sign-in failed. Start sign-in again.",
                        )
                    };
                    let _ = updates.send(update);
                }
            }
        });
        Ok(initial)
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
            stop_flow(flow).await;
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
    /// [Self::logout] that also removes GOAT's stored browser sign-in under `data_dir`
    /// (crate::stored_sign_in), as the engine helper's sign-out did (auth.ts `logout`).
    pub async fn logout_with(
        &self,
        target: &ProviderTarget,
        data_dir: Option<&std::path::Path>,
    ) -> Result<ProviderAuthState, EngineError> {
        if api_key(target) {
            return Err(EngineError::NotAllowed(
                "Remove CURSOR_API_KEY from this provider's environment to disconnect it.".into(),
            ));
        }
        let mut active = self.active.lock().await;
        if let Some(flow) = active.remove(&key(target)) {
            stop_flow(flow).await;
        }
        drop(active);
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
        if !matches!(result, Ok(Ok(status)) if status.success()) {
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
