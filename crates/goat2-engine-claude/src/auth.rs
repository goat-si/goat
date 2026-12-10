//! Claude sign-in (v1 `ClaudeAuth.ts`, `providerLoginTerminal.ts`, `providerAuthFlow.ts` at
//! `916b5ccc1b2`): one method, "Sign in with Claude", which runs `claude auth login` in a
//! terminal (a Unix pseudo-terminal, or a Windows pseudo console) with the instance's binary,
//! environment and Claude home (`CLAUDE_CONFIG_DIR`). When the command exits 0 the flow checks
//! `claude auth status`. Logout runs `claude auth logout`.
//!
//! Browser sign-in: Claude Code (2.1.288, measured) hands `BROWSER` a one-click sign-in page whose
//! callback is its own `localhost` listener, and prints a manual page whose code the person pastes
//! into the terminal. The flow sets `BROWSER` to a small capture script in a private folder made for
//! the flow, so the CLI opens nothing itself; the page it asked for becomes the state's
//! `authorization_url`, which the app opens as a button. Without a captured page within
//! [BROWSER_HANDOFF_GRACE] (the CLI could not run the script), the printed page is offered. The first
//! link offered stays: the app opens a flow's link once. Links are offered only for `https` pages on
//! Claude's or Anthropic's hosts ([valid_sign_in_url]). The terminal stays available for a code.
//!
//! Phases and messages follow v1: the start state is `waiting` with a terminal interaction
//! (v1 publishes `starting` and then `waiting` within the same start), each output chunk
//! updates it, then `verifying`, then `succeeded` or `failed`; cancel gives `cancelled`;
//! a flow expires after 5 minutes. Terminal output keeps the last 16,384 characters with a running
//! offset (v1). What the person types is a secret: it goes to the terminal and nowhere else (no
//! log, state, event or error); the Unix terminal's own echo is turned off, and a typed value that
//! shows up in the output anyway (the Windows console's echo, or the CLI printing it) is masked.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use goat2_contracts::{
    CredentialOwner, ProviderAuthInteraction, ProviderAuthMethod, ProviderAuthMethodType,
    ProviderAuthPhase, ProviderAuthResponse, ProviderAuthState,
};
use goat2_engine_api::{EngineError, ProviderTarget};
use tokio::sync::mpsc;

use crate::launch::LaunchOptions;

mod capture;
#[allow(unused_imports, reason = "the parent re-exports what capture defines")]
pub(crate) use capture::*;

#[cfg(test)]
mod tests;

/// v1 method id and texts (ClaudeAuth.ts:52-58).
pub const METHOD_ID: &str = "claude-login";
const INTERACTION_ID: &str = "terminal";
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
    vec![ProviderAuthMethod {
        id: METHOD_ID.to_string(),
        account_email: None,
        can_remove: None,
        name: "Sign in with Claude".to_string(),
        description: Some("Sign in using the official Claude Code CLI.".to_string()),
        r#type: ProviderAuthMethodType::Terminal,
    }]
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
    }
}

struct Flow {
    id: String,
    state: Mutex<ProviderAuthState>,
    updates: Mutex<Option<mpsc::UnboundedSender<ProviderAuthState>>>,
    #[cfg(any(unix, windows))]
    terminal: pty::Terminal,
    /// The capture script `BROWSER` runs (None: no script, the printed page is offered at once).
    capture: Option<Capture>,
    /// The first sign-in page the CLI printed, and when.
    printed: Mutex<Option<(String, Instant)>>,
    /// A link was offered; it stays.
    linked: std::sync::atomic::AtomicBool,
    /// What the person typed, masked wherever it shows up in the output.
    typed: Mutex<goat2_engine_api::terminal_text::TypedInput>,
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

    /// Offers the sign-in link once: the page the CLI handed `BROWSER`, else the printed page
    /// when there is no capture script or it delivered nothing within [BROWSER_HANDOFF_GRACE].
    fn offer_link(&self) {
        use std::sync::atomic::Ordering;
        if self.linked.load(Ordering::SeqCst) {
            return;
        }
        let url = self.capture.as_ref().and_then(Capture::url).or_else(|| {
            let printed = self.printed.lock().ok()?.clone()?;
            (self.capture.is_none() || printed.1.elapsed() >= BROWSER_HANDOFF_GRACE)
                .then_some(printed.0)
        });
        let Some(url) = url else { return };
        self.linked.store(true, Ordering::SeqCst);
        self.publish(|s| {
            if s.phase == ProviderAuthPhase::Waiting && s.authorization_url.is_none() {
                s.authorization_url = Some(url);
            }
        });
    }

    /// The transcript (ending at running offset `end`) with what the person typed masked.
    fn masked(&self, transcript: &str, end: u64) -> String {
        match self.typed.lock() {
            Ok(typed) => typed.mask(transcript, end),
            Err(poisoned) => poisoned.into_inner().mask(transcript, end),
        }
    }

    /// Nothing typed yet: output is scanned for a printed sign-in page only until then, so an
    /// echoed paste (a callback URL with its code) never becomes the sign-in link.
    fn nothing_typed(&self) -> bool {
        match self.typed.lock() {
            Ok(typed) => typed.is_empty(),
            Err(poisoned) => poisoned.into_inner().is_empty(),
        }
    }
}

/// Sign-in flows by provider instance; at most one runs per instance.
#[derive(Default)]
pub struct AuthFlows {
    flows: Mutex<HashMap<String, Arc<Flow>>>,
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
            #[cfg(any(unix, windows))]
            flow.terminal.kill();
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
            #[cfg(any(unix, windows))]
            flow.terminal.kill();
        }
    }

    #[cfg(not(any(unix, windows)))]
    pub async fn start(
        self: &Arc<Self>,
        _launch: LaunchOptions,
        _target: &ProviderTarget,
        _method_id: Option<String>,
        _updates: mpsc::UnboundedSender<ProviderAuthState>,
    ) -> Result<ProviderAuthState, EngineError> {
        Err(EngineError::Unsupported("auth_start".into()))
    }

    #[cfg(any(unix, windows))]
    pub async fn start(
        self: &Arc<Self>,
        launch: LaunchOptions,
        target: &ProviderTarget,
        method_id: Option<String>,
        updates: mpsc::UnboundedSender<ProviderAuthState>,
    ) -> Result<ProviderAuthState, EngineError> {
        if method_id.as_deref().is_some_and(|m| m != METHOD_ID) {
            return Err(EngineError::Unsupported(
                "The provider did not advertise this sign-in method.".into(),
            ));
        }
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
        }));
        let flow = Arc::new(Flow {
            id: id.clone(),
            state: Mutex::new(state.clone()),
            updates: Mutex::new(Some(updates)),
            terminal,
            capture,
            printed: Mutex::new(None),
            linked: std::sync::atomic::AtomicBool::new(false),
            typed: Mutex::new(Default::default()),
        });
        // The new flow replaces a running one in one step, so two starts for the same instance
        // never leave a sign-in nobody can answer or cancel; the replaced one is stopped.
        let previous = self
            .flows
            .lock()
            .ok()
            .and_then(|mut flows| flows.insert(instance.clone(), flow.clone()));
        if let Some(previous) = previous {
            previous.publish(cancelled);
            previous.terminal.kill();
        }
        // Output: each chunk replaces the transcript (last 16,384 UTF-16 units, as v1 measures a
        // JavaScript string) and moves the offset by the same units.
        let reader = flow.terminal.reader();
        let output_flow = flow.clone();
        let (output_done, output_closed) = tokio::sync::oneshot::channel::<()>();
        std::thread::spawn(move || {
            let mut transcript = String::new();
            let mut offset: u64 = 0;
            let mut pending: Vec<u8> = Vec::new();
            // Lines are scanned for the printed sign-in page until one is found.
            let mut line_buf = String::new();
            let mut seen_printed = false;
            let mut buffer = [0u8; 4096];
            while let Ok(read) = reader.read(&mut buffer) {
                if read == 0 {
                    break;
                }
                pending.extend_from_slice(&buffer[..read]);
                // Keep an incomplete UTF-8 sequence for the next read.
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
                            if let Ok(mut printed) = output_flow.printed.lock() {
                                *printed = Some((url, Instant::now()));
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
                        s.interaction = Some(Some(ProviderAuthInteraction::Terminal {
                            id: INTERACTION_ID.into(),
                            output: text,
                            output_offset: Some(offset),
                        }));
                    }
                });
            }
            let _ = output_done.send(());
        });
        // The task holds the flows weakly and waits without a blocking-pool thread, so neither a
        // dropped factory nor a runtime shutting down waits on an open sign-in.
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
                    if let Some(code) = finish_flow.terminal.try_wait() {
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
                    finish_flow.terminal.kill();
                    finish_flow.publish(|s| failed(s, "Sign-in expired. Start again."));
                    remove(&instance, &finish_flow.id);
                    return;
                }
            };
            // The last output lands before the result; something the CLI left holding the
            // terminal does not keep the flow waiting.
            let _ = tokio::time::timeout(Duration::from_secs(5), output_closed).await;
            if finish_flow.ended() {
                remove(&instance, &finish_flow.id);
                return;
            }
            if code != Some(0) {
                finish_flow.publish(|s| {
                    failed(s, "The provider login command did not finish successfully.")
                });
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
                        == goat2_contracts::ServerProviderAuthStatus::Authenticated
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

    /// Terminal input and size for the running flow. The data is written to the terminal only.
    pub fn respond(
        &self,
        target: &ProviderTarget,
        flow_id: &str,
        interaction_id: &str,
        response: ProviderAuthResponse,
    ) -> Result<ProviderAuthState, EngineError> {
        let flow = self.flow(target, flow_id)?;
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
        // Recorded before it reaches the terminal, with the output offset at that moment, so its
        // echo is masked from the first character.
        let at = match flow.current().interaction {
            Some(Some(ProviderAuthInteraction::Terminal { output_offset, .. })) => {
                output_offset.unwrap_or(0)
            }
            _ => 0,
        };
        match flow.typed.lock() {
            Ok(mut typed) => typed.push(&data, at),
            Err(poisoned) => poisoned.into_inner().push(&data, at),
        }
        #[cfg(any(unix, windows))]
        {
            let unavailable = || {
                EngineError::Unavailable(
                    "The provider sign-in terminal is no longer available.".into(),
                )
            };
            if let Some(size) = size {
                flow.terminal
                    .resize(size.cols, size.rows)
                    .map_err(|_| unavailable())?;
            }
            if !data.is_empty() {
                flow.terminal
                    .write(data.as_bytes())
                    .map_err(|_| unavailable())?;
            }
        }
        #[cfg(not(any(unix, windows)))]
        let _ = (data, size);
        Ok(flow.current())
    }

    pub fn cancel(
        &self,
        target: &ProviderTarget,
        flow_id: &str,
    ) -> Result<ProviderAuthState, EngineError> {
        let flow = self.flow(target, flow_id)?;
        let state = flow.publish(cancelled).unwrap_or_else(|| flow.current());
        #[cfg(any(unix, windows))]
        flow.terminal.kill();
        self.remove(target.instance_id.as_str(), flow_id);
        Ok(state)
    }

    /// v1 logout: stop a running sign-in, run `claude auth logout`, answer idle ("Signed out.").
    pub async fn logout(
        &self,
        launch: &LaunchOptions,
        target: &ProviderTarget,
    ) -> Result<ProviderAuthState, EngineError> {
        self.stop(target.instance_id.as_str());
        match crate::probe::run(launch, &["auth", "logout"]).await {
            Ok((true, _)) => {
                let mut state = base_state(target);
                state.message = Some("Signed out.".into());
                Ok(state)
            }
            _ => Err(EngineError::Unavailable(
                "Could not sign out. Try again.".into(),
            )),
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
