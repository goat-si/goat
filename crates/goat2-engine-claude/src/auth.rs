//! Claude sign-in (v1 `ClaudeAuth.ts`, `providerLoginTerminal.ts`, `providerAuthFlow.ts` at
//! `916b5ccc1b2`) plus remote/headless credential methods (`setup-token` and `api-key`) and
//! automatic/manual loopback callback completion for `claude auth login`.
//!
//! Browser sign-in: Claude Code hands `BROWSER` a one-click sign-in page whose callback is its own
//! `localhost` listener, and prints a manual page whose code the person pastes into the terminal.
//! The flow sets `BROWSER` to a small capture script in a private folder made for the flow, so the
//! CLI opens nothing itself; the page it asked for becomes the state's `authorization_url` (and
//! `Terminal.url` + `accepts_callback: Some(true)` when it carries a loopback `redirect_uri` with
//! `state`). Pasted or relayed callback URLs are validated and delivered ONLY to the child CLI's
//! verified socket (`deliver_to_owned_listener`).
//!
//! Remote/headless credential methods (`setup-token` -> `CLAUDE_CODE_OAUTH_TOKEN`, `api-key` ->
//! `ANTHROPIC_API_KEY`) verify the submitted credential against Anthropic's `/v1/models` endpoint
//! (with redirects disabled) BEFORE persisting to `provider-secrets.json` via
//! `SignInEnvironmentStore`, never clobber user-managed environment variables, and remove only
//! GOAT-managed variables on logout.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use goat2_contracts::{
    CredentialOwner, ProviderAuthInteraction, ProviderAuthMethod, ProviderAuthMethodType,
    ProviderAuthPhase, ProviderAuthResponse, ProviderAuthState, ProviderCredentialField,
    ServerProviderAuthStatus,
};
use goat2_engine_api::headless_auth::classify_headless_auth_error;
use goat2_engine_api::loopback_callback::{
    ListenerOwner, LoopbackCallback, checked_target, deliver_to_owned_listener,
    owner_verification_supported, parse_loopback_callback_for_hosts,
};
use goat2_engine_api::{EngineError, ProviderTarget, SignInEnvironmentStore};
use tokio::sync::mpsc;

use crate::launch::LaunchOptions;

mod capture;
#[allow(unused_imports, reason = "the parent re-exports what capture defines")]
pub(crate) use capture::*;
mod verify;

#[cfg(test)]
mod tests;

/// v1 method id and texts (ClaudeAuth.ts:52-58).
pub const METHOD_ID: &str = "claude-login";
pub const METHOD_SETUP_TOKEN: &str = "setup-token";
pub const METHOD_API_KEY: &str = "api-key";

const INTERACTION_ID: &str = "terminal";
const CREDENTIALS_INTERACTION_ID: &str = "credentials";
const SETUP_TOKEN_FIELD: &str = "token";
const API_KEY_FIELD: &str = "apiKey";
const CLAUDE_OAUTH_TOKEN_ENV: &str = "CLAUDE_CODE_OAUTH_TOKEN";
const ANTHROPIC_API_KEY_ENV: &str = "ANTHROPIC_API_KEY";

/// v1 `providerAuthFlow` default timeout.
const FLOW_TIMEOUT: Duration = Duration::from_secs(300);
/// v1 terminal transcript size.
const TRANSCRIPT_CHARS: usize = 16_384;
/// How long the CLI's browser hand-off may take before the printed page is offered instead.
const BROWSER_HANDOFF_GRACE: Duration = Duration::from_secs(5);
/// Longest sign-in link offered.
const MAX_SIGN_IN_URL_BYTES: usize = 16_384;
/// Claude's and Anthropic's sign-in hosts (and their subdomains): `claude.com` (Claude Code
/// 2.1.288), `claude.ai` and `console.anthropic.com` (older builds, `--console`).
const SIGN_IN_HOSTS: &[&str] = &["claude.com", "claude.ai", "anthropic.com"];

pub fn methods() -> Vec<ProviderAuthMethod> {
    vec![
        ProviderAuthMethod {
            id: METHOD_ID.to_string(),
            account_email: None,
            can_remove: None,
            name: "Sign in with Claude".to_string(),
            description: Some("Sign in using the official Claude Code CLI.".to_string()),
            r#type: ProviderAuthMethodType::Terminal,
        },
        ProviderAuthMethod {
            id: METHOD_SETUP_TOKEN.to_string(),
            account_email: None,
            can_remove: None,
            name: "Use Claude setup token".to_string(),
            description: Some(
                "Paste a long-lived token from `claude setup-token` (recommended for remote or headless servers)."
                    .to_string(),
            ),
            r#type: ProviderAuthMethodType::Credentials,
        },
        ProviderAuthMethod {
            id: METHOD_API_KEY.to_string(),
            account_email: None,
            can_remove: None,
            name: "Use Anthropic API key".to_string(),
            description: Some(
                "Authenticate with an Anthropic API key for API billing or headless servers."
                    .to_string(),
            ),
            r#type: ProviderAuthMethodType::Credentials,
        },
    ]
}

fn base_state(target: &ProviderTarget) -> ProviderAuthState {
    ProviderAuthState {
        instance_id: target.instance_id.clone(),
        phase: ProviderAuthPhase::Idle,
        flow_id: None,
        authorization_url: None,
        expires_at: None,
        message: None,
        methods: Some(methods()),
        interaction: None,
        credential_owner: Some(CredentialOwner::Provider),
        loopback_relay: None,
        failure: None,
    }
}

enum FlowKind {
    #[cfg(any(unix, windows))]
    Terminal {
        terminal: pty::Terminal,
        /// The capture script `BROWSER` runs (None: no script, the printed page is offered at once).
        capture: Option<Capture>,
        /// The first sign-in page the CLI printed, and when.
        printed: Mutex<Option<(String, Instant)>>,
        /// A link was offered; it stays.
        linked: AtomicBool,
        /// What the person typed, masked wherever it shows up in the output.
        typed: Mutex<goat2_engine_api::terminal_text::TypedInput>,
        /// Loopback callback parsed from the captured OAuth URL (when present).
        callback: Mutex<Option<LoopbackCallback>>,
        /// Guards against concurrent `complete()` delivery.
        completing: AtomicBool,
    },
    Credentials {
        env_name: &'static str,
        field_name: &'static str,
        launch: LaunchOptions,
        submitting: AtomicBool,
    },
}

struct Flow {
    id: String,
    state: Mutex<ProviderAuthState>,
    updates: Mutex<Option<mpsc::UnboundedSender<ProviderAuthState>>>,
    kind: FlowKind,
}

impl Flow {
    fn current(&self) -> ProviderAuthState {
        self.state
            .lock()
            .map(|s| s.clone())
            .unwrap_or_else(|e| e.into_inner().clone())
    }

    /// Publish a change unless the flow already ended; a terminal phase drops the sender.
    fn publish(&self, change: impl FnOnce(&mut ProviderAuthState)) -> Option<ProviderAuthState> {
        let mut updates = self.updates.lock().ok()?;
        let sender = updates.as_ref()?;
        let mut state = self.state.lock().ok()?;
        change(&mut state);
        let _ = sender.send(state.clone());
        if matches!(
            state.phase,
            ProviderAuthPhase::Succeeded | ProviderAuthPhase::Failed | ProviderAuthPhase::Cancelled
        ) {
            *updates = None;
        }
        Some(state.clone())
    }

    fn ended(&self) -> bool {
        self.updates.lock().map(|u| u.is_none()).unwrap_or(true)
    }

    fn kill_if_terminal(&self) {
        #[cfg(any(unix, windows))]
        if let FlowKind::Terminal { terminal, .. } = &self.kind {
            terminal.kill();
        }
    }

    /// Offers the sign-in link once: the page the CLI handed `BROWSER`, else the printed page
    /// when there is no capture script or it delivered nothing within [BROWSER_HANDOFF_GRACE].
    #[cfg(any(unix, windows))]
    fn offer_link(&self) {
        let FlowKind::Terminal {
            terminal,
            capture,
            printed,
            linked,
            callback,
            ..
        } = &self.kind
        else {
            return;
        };
        if linked.load(Ordering::SeqCst) {
            return;
        }
        let url = capture.as_ref().and_then(Capture::url).or_else(|| {
            let printed = printed.lock().ok()?.clone()?;
            (capture.is_none() || printed.1.elapsed() >= BROWSER_HANDOFF_GRACE).then_some(printed.0)
        });
        let Some(url) = url else { return };
        linked.store(true, Ordering::SeqCst);
        let parsed_cb = if terminal.pid() != 0 && owner_verification_supported() {
            parse_loopback_callback_for_hosts(&url, SIGN_IN_HOSTS, false)
        } else {
            None
        };
        let accepts_cb = parsed_cb.as_ref().map(|_| true);
        if let Ok(mut cb_slot) = callback.lock() {
            *cb_slot = parsed_cb;
        }
        self.publish(|s| {
            if s.phase == ProviderAuthPhase::Waiting && s.authorization_url.is_none() {
                s.authorization_url = Some(url);
                if let Some(Some(ProviderAuthInteraction::Terminal {
                    accepts_callback: ref mut term_accepts,
                    ..
                })) = s.interaction
                {
                    *term_accepts = accepts_cb;
                }
            }
        });
    }

    /// The transcript (ending at running offset `end`) with what the person typed masked.
    #[cfg(any(unix, windows))]
    fn masked(&self, transcript: &str, end: u64) -> String {
        let FlowKind::Terminal { typed, .. } = &self.kind else {
            return transcript.to_owned();
        };
        match typed.lock() {
            Ok(typed) => typed.mask(transcript, end),
            Err(poisoned) => poisoned.into_inner().mask(transcript, end),
        }
    }

    /// Nothing typed yet: output is scanned for a printed sign-in page only until then, so an
    /// echoed paste (a callback URL with its code) never becomes the sign-in link.
    #[cfg(any(unix, windows))]
    fn nothing_typed(&self) -> bool {
        let FlowKind::Terminal { typed, .. } = &self.kind else {
            return true;
        };
        match typed.lock() {
            Ok(typed) => typed.is_empty(),
            Err(poisoned) => poisoned.into_inner().is_empty(),
        }
    }

    fn current_terminal_output(&self) -> String {
        match self.current().interaction {
            Some(Some(ProviderAuthInteraction::Terminal { output, .. })) => output,
            _ => String::new(),
        }
    }
}

/// Sign-in flows by provider instance; at most one runs per instance.
#[derive(Default)]
pub struct AuthFlows {
    flows: Mutex<HashMap<String, Arc<Flow>>>,
    env_store: OnceLock<Arc<dyn SignInEnvironmentStore>>,
}

/// A dropped factory (host shutting down) stops every open sign-in.
impl Drop for AuthFlows {
    fn drop(&mut self) {
        let flows: Vec<Arc<Flow>> = match self.flows.get_mut() {
            Ok(flows) => flows.drain().map(|(_, flow)| flow).collect(),
            Err(poisoned) => poisoned
                .into_inner()
                .drain()
                .map(|(_, flow)| flow)
                .collect(),
        };
        for flow in flows {
            flow.publish(cancelled);
            flow.kill_if_terminal();
        }
    }
}

impl std::fmt::Debug for AuthFlows {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuthFlows").finish_non_exhaustive()
    }
}

fn not_running() -> EngineError {
    EngineError::Unavailable("This sign-in is no longer running. Start again.".into())
}

impl AuthFlows {
    pub fn set_environment_store(&self, store: Arc<dyn SignInEnvironmentStore>) {
        let _ = self.env_store.set(store);
    }

    fn flow(&self, target: &ProviderTarget, flow_id: &str) -> Result<Arc<Flow>, EngineError> {
        self.flows
            .lock()
            .ok()
            .and_then(|flows| flows.get(target.instance_id.as_str()).cloned())
            .filter(|flow| flow.id == flow_id && !flow.ended())
            .ok_or_else(not_running)
    }

    fn remove(&self, instance: &str, flow_id: &str) {
        if let Ok(mut flows) = self.flows.lock()
            && flows.get(instance).is_some_and(|f| f.id == flow_id)
        {
            flows.remove(instance);
        }
    }

    /// Stop the instance's running flow (cancelled), if any.
    fn stop(&self, instance: &str) {
        let flow = self.flows.lock().ok().and_then(|mut f| f.remove(instance));
        if let Some(flow) = flow {
            flow.publish(cancelled);
            flow.kill_if_terminal();
        }
    }

    fn install_flow(&self, instance: String, flow: Arc<Flow>) {
        let previous = self
            .flows
            .lock()
            .ok()
            .and_then(|mut flows| flows.insert(instance, flow));
        if let Some(previous) = previous {
            previous.publish(cancelled);
            previous.kill_if_terminal();
        }
    }

    fn start_credentials_flow(
        self: &Arc<Self>,
        launch: LaunchOptions,
        target: &ProviderTarget,
        method: &str,
        updates: mpsc::UnboundedSender<ProviderAuthState>,
    ) -> Result<ProviderAuthState, EngineError> {
        if self.env_store.get().is_none() {
            return Err(EngineError::Unavailable(
                "This GOAT 2 host cannot save sign-in credentials.".into(),
            ));
        }
        let (env_name, field_name, label, prompt_msg) = match method {
            METHOD_SETUP_TOKEN => (
                CLAUDE_OAUTH_TOKEN_ENV,
                SETUP_TOKEN_FIELD,
                "Claude setup token",
                "Run `claude setup-token` on a machine with a browser, then paste the token below.",
            ),
            METHOD_API_KEY => (
                ANTHROPIC_API_KEY_ENV,
                API_KEY_FIELD,
                "Anthropic API key",
                "Enter an Anthropic API key to verify and save for this provider.",
            ),
            _ => {
                return Err(EngineError::Unsupported(
                    "The provider did not advertise this sign-in method.".into(),
                ));
            }
        };
        if std::env::var_os(env_name).is_some_and(|v| !v.is_empty()) {
            return Err(EngineError::NotAllowed(format!(
                "Remove {env_name} from the host environment before saving a managed credential here."
            )));
        }
        let instance = target.instance_id.to_string();
        let id = format!("claude-auth-{}", crate::util::uuid());
        let expires = chrono_like_now_plus(FLOW_TIMEOUT);
        let mut state = base_state(target);
        state.phase = ProviderAuthPhase::Waiting;
        state.flow_id = Some(id.clone());
        state.expires_at = Some(expires);
        state.message = Some(prompt_msg.into());
        state.interaction = Some(Some(ProviderAuthInteraction::Credentials {
            id: CREDENTIALS_INTERACTION_ID.into(),
            fields: vec![ProviderCredentialField {
                name: field_name.into(),
                label: label.into(),
                secret: true,
            }],
        }));
        let flow = Arc::new(Flow {
            id: id.clone(),
            state: Mutex::new(state.clone()),
            updates: Mutex::new(Some(updates)),
            kind: FlowKind::Credentials {
                env_name,
                field_name,
                launch,
                submitting: AtomicBool::new(false),
            },
        });
        self.install_flow(instance.clone(), flow.clone());

        // Expire idle credentials prompts after FLOW_TIMEOUT.
        let flows = Arc::downgrade(self);
        tokio::spawn(async move {
            tokio::time::sleep(FLOW_TIMEOUT).await;
            if !flow.ended() {
                flow.publish(|s| failed(s, "Sign-in expired. Start again."));
                if let Some(flows) = flows.upgrade() {
                    flows.remove(&instance, &flow.id);
                }
            }
        });
        Ok(state)
    }

    pub async fn start(
        self: &Arc<Self>,
        launch: LaunchOptions,
        target: &ProviderTarget,
        method_id: Option<String>,
        updates: mpsc::UnboundedSender<ProviderAuthState>,
    ) -> Result<ProviderAuthState, EngineError> {
        match method_id.as_deref() {
            Some(METHOD_SETUP_TOKEN) => {
                return self.start_credentials_flow(launch, target, METHOD_SETUP_TOKEN, updates);
            }
            Some(METHOD_API_KEY) => {
                return self.start_credentials_flow(launch, target, METHOD_API_KEY, updates);
            }
            None | Some(METHOD_ID) => {}
            Some(_) => {
                return Err(EngineError::Unsupported(
                    "The provider did not advertise this sign-in method.".into(),
                ));
            }
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (launch, target, updates);
            return Err(EngineError::Unsupported("auth_start".into()));
        }
        #[cfg(any(unix, windows))]
        {
            let mut launch = launch;
            crate::probe::preflight(&mut launch)
                .await
                .map_err(EngineError::StartFailed)?;
            let instance = target.instance_id.to_string();
            let capture = Capture::new();
            let browser: Vec<(&str, String)> = capture
                .iter()
                .map(|c| ("BROWSER", c.browser.clone()))
                .collect();
            let terminal =
                pty::Terminal::spawn(&launch, &["auth", "login"], &browser).map_err(|_| {
                    EngineError::StartFailed("Could not open the provider sign-in terminal.".into())
                })?;
            let id = format!("claude-auth-{}", crate::util::uuid());
            let expires = chrono_like_now_plus(FLOW_TIMEOUT);
            let mut state = base_state(target);
            state.phase = ProviderAuthPhase::Waiting;
            state.flow_id = Some(id.clone());
            state.expires_at = Some(expires);
            state.message = Some("Complete sign-in to continue.".into());
            state.interaction = Some(Some(ProviderAuthInteraction::Terminal {
                id: INTERACTION_ID.into(),
                output: String::new(),
                output_offset: Some(0),
                accepts_callback: None,
            }));
            let flow = Arc::new(Flow {
                id: id.clone(),
                state: Mutex::new(state.clone()),
                updates: Mutex::new(Some(updates)),
                kind: FlowKind::Terminal {
                    terminal,
                    capture,
                    printed: Mutex::new(None),
                    linked: AtomicBool::new(false),
                    typed: Mutex::new(Default::default()),
                    callback: Mutex::new(None),
                    completing: AtomicBool::new(false),
                },
            });
            self.install_flow(instance.clone(), flow.clone());

            let reader = match &flow.kind {
                FlowKind::Terminal { terminal, .. } => terminal.reader(),
                FlowKind::Credentials { .. } => unreachable!(),
            };
            let output_flow = flow.clone();
            let (output_done, output_closed) = tokio::sync::oneshot::channel::<()>();
            std::thread::spawn(move || {
                let mut transcript = String::new();
                let mut offset: u64 = 0;
                let mut pending: Vec<u8> = Vec::new();
                let mut line_buf = String::new();
                let mut seen_printed = false;
                let mut buffer = [0u8; 4096];
                while let Ok(read) = reader.read(&mut buffer) {
                    if read == 0 {
                        break;
                    }
                    pending.extend_from_slice(&buffer[..read]);
                    let valid = match std::str::from_utf8(&pending) {
                        Ok(_) => pending.len(),
                        Err(error) if error.error_len().is_none() => error.valid_up_to(),
                        Err(_) => pending.len(),
                    };
                    let chunk = String::from_utf8_lossy(&pending[..valid]).into_owned();
                    pending.drain(..valid);
                    if chunk.is_empty() {
                        continue;
                    }
                    offset += append_output(&mut transcript, &chunk);
                    if !seen_printed && output_flow.nothing_typed() {
                        line_buf.push_str(&chunk);
                        while let Some(pos) = line_buf.find(['\n', '\r']) {
                            let line: String = line_buf.drain(..=pos).collect();
                            if let Some(url) = line_sign_in_url(&line) {
                                if let FlowKind::Terminal { printed, .. } = &output_flow.kind
                                    && let Ok(mut slot) = printed.lock()
                                {
                                    *slot = Some((url, Instant::now()));
                                }
                                seen_printed = true;
                                break;
                            }
                        }
                        if line_buf.len() > 2 * MAX_SIGN_IN_URL_BYTES {
                            let cut =
                                line_buf.ceil_char_boundary(line_buf.len() - MAX_SIGN_IN_URL_BYTES);
                            line_buf.drain(..cut);
                        }
                    }
                    let text = output_flow.masked(&transcript, offset);
                    output_flow.publish(|s| {
                        if s.phase == ProviderAuthPhase::Waiting {
                            let prev_accepts = match &s.interaction {
                                Some(Some(ProviderAuthInteraction::Terminal {
                                    accepts_callback,
                                    ..
                                })) => *accepts_callback,
                                _ => None,
                            };
                            s.interaction = Some(Some(ProviderAuthInteraction::Terminal {
                                id: INTERACTION_ID.into(),
                                output: text,
                                output_offset: Some(offset),
                                accepts_callback: prev_accepts,
                            }));
                        }
                    });
                }
                let _ = output_done.send(());
            });

            let flows = Arc::downgrade(self);
            let remove = move |instance: &str, id: &str| {
                if let Some(flows) = flows.upgrade() {
                    flows.remove(instance, id);
                }
            };
            let finish_flow = flow.clone();
            tokio::spawn(async move {
                let exit = tokio::time::timeout(FLOW_TIMEOUT, async {
                    loop {
                        if let FlowKind::Terminal { terminal, .. } = &finish_flow.kind
                            && let Some(code) = terminal.try_wait()
                        {
                            return code;
                        }
                        finish_flow.offer_link();
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                })
                .await;
                let code = match exit {
                    Ok(code) => code,
                    Err(_) => {
                        finish_flow.kill_if_terminal();
                        finish_flow.publish(|s| failed(s, "Sign-in expired. Start again."));
                        remove(&instance, &finish_flow.id);
                        return;
                    }
                };
                let _ = tokio::time::timeout(Duration::from_secs(5), output_closed).await;
                if finish_flow.ended() {
                    remove(&instance, &finish_flow.id);
                    return;
                }
                if code != Some(0) {
                    let transcript = finish_flow.current_terminal_output();
                    let failure_msg = classify_headless_auth_error(&transcript)
                        .map(|g| {
                            format!(
                                "{} You can also sign in with a Claude setup token or Anthropic API key.",
                                g.message
                            )
                        })
                        .unwrap_or_else(|| {
                            "The provider login command did not finish successfully.".to_owned()
                        });
                    finish_flow.publish(|s| failed(s, &failure_msg));
                    remove(&instance, &finish_flow.id);
                    return;
                }
                finish_flow.publish(|s| {
                    s.phase = ProviderAuthPhase::Verifying;
                    s.interaction = Some(None);
                    s.authorization_url = None;
                    s.message = Some("Checking provider sign-in.".into());
                });
                let signed_in = match crate::probe::run(&launch, &["auth", "status"]).await {
                    Ok((_, stdout)) => {
                        crate::probe::parse_auth_status(&stdout).status
                            == ServerProviderAuthStatus::Authenticated
                    }
                    Err(_) => false,
                };
                finish_flow.publish(|s| {
                    if signed_in {
                        s.phase = ProviderAuthPhase::Succeeded;
                        s.interaction = Some(None);
                        s.authorization_url = None;
                        s.expires_at = None;
                        s.message = Some("Sign-in complete.".into());
                    } else {
                        failed(s, "Claude could not confirm the authentication change.");
                    }
                });
                remove(&instance, &finish_flow.id);
            });
            Ok(state)
        }
    }

    /// Answer a running flow: terminal input/resize for `claude-login`, or verified credential
    /// submission for `setup-token` / `api-key`.
    pub async fn respond(
        &self,
        target: &ProviderTarget,
        flow_id: &str,
        interaction_id: &str,
        response: ProviderAuthResponse,
    ) -> Result<ProviderAuthState, EngineError> {
        self.respond_with_verify_base(target, flow_id, interaction_id, response, None)
            .await
    }

    pub(crate) async fn respond_with_verify_base(
        &self,
        target: &ProviderTarget,
        flow_id: &str,
        interaction_id: &str,
        response: ProviderAuthResponse,
        verify_base_url: Option<&str>,
    ) -> Result<ProviderAuthState, EngineError> {
        let flow = self.flow(target, flow_id)?;
        match &flow.kind {
            #[cfg(any(unix, windows))]
            FlowKind::Terminal {
                terminal, typed, ..
            } => {
                if interaction_id != INTERACTION_ID {
                    return Err(EngineError::Unsupported(
                        "This sign-in is not waiting for that answer.".into(),
                    ));
                }
                let ProviderAuthResponse::Terminal { data, size } = response else {
                    return Err(EngineError::Unsupported(
                        "This sign-in takes terminal input only.".into(),
                    ));
                };
                let at = match flow.current().interaction {
                    Some(Some(ProviderAuthInteraction::Terminal { output_offset, .. })) => {
                        output_offset.unwrap_or(0)
                    }
                    _ => 0,
                };
                match typed.lock() {
                    Ok(mut typed) => typed.push(&data, at),
                    Err(poisoned) => poisoned.into_inner().push(&data, at),
                }
                let unavailable = || {
                    EngineError::Unavailable(
                        "The provider sign-in terminal is no longer available.".into(),
                    )
                };
                if let Some(size) = size {
                    terminal
                        .resize(size.cols, size.rows)
                        .map_err(|_| unavailable())?;
                }
                if !data.is_empty() {
                    terminal.write(data.as_bytes()).map_err(|_| unavailable())?;
                }
                Ok(flow.current())
            }
            FlowKind::Credentials {
                env_name,
                field_name,
                launch,
                submitting,
            } => {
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
                    .get(*field_name)
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        EngineError::Unavailable("Enter a credential value to continue.".into())
                    })?;
                if secret.chars().count() < 6 {
                    return Err(EngineError::Unavailable(
                        "The credential is too short to be valid.".into(),
                    ));
                }
                let Some(store) = self.env_store.get() else {
                    return Err(EngineError::Unavailable(
                        "This GOAT 2 host cannot save sign-in credentials.".into(),
                    ));
                };
                if submitting
                    .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                    .is_err()
                {
                    return Err(EngineError::Unavailable(
                        "Credentials are already being verified.".into(),
                    ));
                }
                flow.publish(|s| {
                    s.phase = ProviderAuthPhase::Verifying;
                    s.interaction = Some(None);
                    s.message = Some("Verifying credentials with Claude…".into());
                });
                // Authoritatively verify against Anthropic's `/v1/models` BEFORE committing to
                // `provider-secrets.json` (P1-1 / P1-4): `claude auth status` alone reports
                // `loggedIn: true` for arbitrary fake env tokens.
                if let Err(reason) = verify::verify_claude_credential(
                    env_name,
                    &secret,
                    &launch.env,
                    verify_base_url,
                )
                .await
                {
                    drop(secret);
                    let end = flow
                        .publish(|s| {
                            failed(s, &reason);
                        })
                        .unwrap_or_else(|| flow.current());
                    self.remove(target.instance_id.as_str(), flow_id);
                    return Ok(end);
                }
                let mut to_store = BTreeMap::new();
                to_store.insert((*env_name).to_owned(), secret);
                let end = match store.store(target.instance_id.as_str(), to_store) {
                    Ok(()) => flow
                        .publish(|s| {
                            s.phase = ProviderAuthPhase::Succeeded;
                            s.interaction = Some(None);
                            s.authorization_url = None;
                            s.expires_at = None;
                            s.message = Some("Sign-in complete.".into());
                        })
                        .unwrap_or_else(|| flow.current()),
                    Err(msg) => flow
                        .publish(|s| failed(s, &msg))
                        .unwrap_or_else(|| flow.current()),
                };
                self.remove(target.instance_id.as_str(), flow_id);
                Ok(end)
            }
        }
    }

    /// Complete a running `claude-login` flow by delivering a validated loopback callback URL
    /// directly to the child CLI's verified socket (P1-1).
    pub async fn complete(
        &self,
        target: &ProviderTarget,
        flow_id: &str,
        callback_url: &str,
    ) -> Result<ProviderAuthState, EngineError> {
        let flow = self.flow(target, flow_id)?;
        #[cfg(not(any(unix, windows)))]
        {
            let _ = callback_url;
            return Err(EngineError::Unsupported("auth_complete".into()));
        }
        #[cfg(any(unix, windows))]
        {
            let FlowKind::Terminal {
                terminal,
                callback,
                completing,
                ..
            } = &flow.kind
            else {
                return Err(EngineError::Unsupported(
                    "This sign-in method does not accept a browser callback URL.".into(),
                ));
            };
            let cb = callback
                .lock()
                .ok()
                .and_then(|c| c.clone())
                .ok_or_else(|| {
                    EngineError::Unavailable(
                        "This sign-in flow is not waiting for a browser callback URL.".into(),
                    )
                })?;
            let request_target = checked_target(callback_url, &cb).ok_or_else(|| {
                EngineError::Unavailable(
                    "That address does not belong to this Claude sign-in. Paste the full callback URL from your browser."
                        .into(),
                )
            })?;
            if completing
                .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                .is_err()
            {
                return Err(EngineError::Unavailable(
                    "A callback is already being delivered for this sign-in.".into(),
                ));
            }
            let pid = terminal.pid();
            let owner = ListenerOwner {
                pid,
                pgid: (pid != 0).then_some(pid),
            };
            if deliver_to_owned_listener(&cb, &request_target, owner)
                .await
                .is_err()
            {
                completing.store(false, Ordering::SeqCst);
                return Err(EngineError::Unavailable(
                    "GOAT could not reach Claude's local sign-in listener. Paste the code in the terminal or try again."
                        .into(),
                ));
            }
            let verifying = flow
                .publish(|s| {
                    if s.phase == ProviderAuthPhase::Waiting {
                        s.phase = ProviderAuthPhase::Verifying;
                        s.message = Some("Checking provider sign-in.".into());
                    }
                })
                .unwrap_or_else(|| flow.current());
            Ok(verifying)
        }
    }

    pub fn cancel(
        &self,
        target: &ProviderTarget,
        flow_id: &str,
    ) -> Result<ProviderAuthState, EngineError> {
        let flow = self.flow(target, flow_id)?;
        let state = flow.publish(cancelled).unwrap_or_else(|| flow.current());
        flow.kill_if_terminal();
        self.remove(target.instance_id.as_str(), flow_id);
        Ok(state)
    }

    /// Logout: stop a running sign-in, remove any GOAT-managed `sign_in_environment` credentials
    /// (never touching user-configured environment variables), and run `claude auth logout`.
    pub async fn logout(
        &self,
        launch: &LaunchOptions,
        target: &ProviderTarget,
    ) -> Result<ProviderAuthState, EngineError> {
        let _permit = crate::probe::before_logout(launch).await.ok_or_else(|| {
            EngineError::Unavailable(
                "Claude is still checking sign-in. Try signing out again.".into(),
            )
        })?;
        self.stop(target.instance_id.as_str());
        let forgotten = match self.env_store.get() {
            Some(store) => store
                .forget(target.instance_id.as_str())
                .map_err(EngineError::Unavailable)?,
            None => Vec::new(),
        };
        let mut launch = launch.clone();
        let cli_logged_out = match crate::probe::preflight(&mut launch).await {
            Ok(_) => matches!(
                crate::probe::run(&launch, &["auth", "logout"]).await,
                Ok((true, _))
            ),
            Err(error) if forgotten.is_empty() => return Err(EngineError::Unavailable(error)),
            Err(_) => false,
        };
        if cli_logged_out || !forgotten.is_empty() {
            let mut state = base_state(target);
            state.message = Some("Signed out.".into());
            Ok(state)
        } else {
            Err(EngineError::Unavailable(
                "Could not sign out. Try again.".into(),
            ))
        }
    }
}

fn failed(state: &mut ProviderAuthState, message: &str) {
    state.phase = ProviderAuthPhase::Failed;
    state.interaction = Some(None);
    state.authorization_url = None;
    state.expires_at = None;
    state.message = Some(message.into());
}

fn cancelled(state: &mut ProviderAuthState) {
    state.phase = ProviderAuthPhase::Cancelled;
    state.interaction = Some(None);
    state.authorization_url = None;
    state.expires_at = None;
    state.message = Some("Sign-in cancelled.".into());
}

/// Appends terminal output and keeps the last [TRANSCRIPT_CHARS] UTF-16 units (v1 slices a
/// JavaScript string, whose length counts UTF-16 units); returns the chunk's length in those units.
#[cfg(any(unix, windows))]
fn append_output(transcript: &mut String, chunk: &str) -> u64 {
    transcript.push_str(chunk);
    let excess = transcript
        .encode_utf16()
        .count()
        .saturating_sub(TRANSCRIPT_CHARS);
    if excess > 0 {
        let mut dropped = 0;
        let cut = transcript
            .char_indices()
            .find(|(_, c)| {
                let enough = dropped >= excess;
                dropped += c.len_utf16();
                enough
            })
            .map_or(transcript.len(), |(i, _)| i);
        transcript.drain(..cut);
    }
    chunk.encode_utf16().count() as u64
}

/// RFC 3339 time `after` from now (UTC).
fn chrono_like_now_plus(after: Duration) -> String {
    crate::util::rfc3339_after(after)
}

#[cfg(unix)]
#[path = "auth/pty_unix.rs"]
mod pty;

#[cfg(windows)]
#[path = "auth/pty_windows.rs"]
mod pty;
