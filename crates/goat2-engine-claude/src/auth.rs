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

/// True for a sign-in page the app may open: `https`, a host that is one of [SIGN_IN_HOSTS] or a
/// subdomain of one, no user info and no port, printable ASCII without spaces, quotes, angle
/// brackets, braces, pipes, carets, backslashes or backticks, at most [MAX_SIGN_IN_URL_BYTES].
pub(crate) fn valid_sign_in_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    if url.len() > MAX_SIGN_IN_URL_BYTES
        || !url
            .bytes()
            .all(|b| b.is_ascii_graphic() && !b"\"'<>\\`{}|^".contains(&b))
    {
        return false;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.is_empty() || authority.contains(['@', ':']) {
        return false;
    }
    let host = authority.to_ascii_lowercase();
    let labels_ok = host
        .split('.')
        .all(|l| !l.is_empty() && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'));
    labels_ok
        && SIGN_IN_HOSTS
            .iter()
            .any(|h| host == *h || host.ends_with(&format!(".{h}")))
}

/// The first sign-in page on one terminal line, escapes (an OSC 8 hyperlink) removed first.
pub(crate) fn line_sign_in_url(line: &str) -> Option<String> {
    let line = goat2_engine_api::terminal_text::strip_ansi(line);
    let start = line.find("https://")?;
    let raw = line[start..]
        .split(|c: char| c.is_whitespace() || c.is_control() || "\"'<>`".contains(c))
        .next()?
        .trim_end_matches(|c: char| ".,;:)]}!".contains(c));
    valid_sign_in_url(raw).then(|| raw.to_owned())
}

/// The private folder holding the flow's `BROWSER` capture script; the script writes the page it
/// is given to `url` there (via `url.tmp` and a rename) and opens nothing. Removed with the flow.
struct Capture {
    dir: PathBuf,
    /// The `BROWSER` value.
    #[cfg_attr(not(any(unix, windows)), allow(dead_code))]
    browser: String,
}

/// Characters a path in `BROWSER` must not hold: whitespace, controls, quotes and what cmd,
/// PowerShell or a POSIX shell reads specially.
fn plain_path(text: &str) -> bool {
    !text
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || "\"'%^&|<>!;$`*?()[]{}".contains(c))
}

impl Capture {
    /// None when the folder or script cannot be made, or its path is not [plain_path]; the
    /// printed page is then offered at once.
    #[cfg_attr(not(any(unix, windows)), allow(dead_code))]
    fn new() -> Option<Self> {
        let dir = std::env::temp_dir().join(format!("goat2-claude-login-{}", crate::util::uuid()));
        goat2_engine_api::private_fs::create_private_dir_all(&dir).ok()?;
        match Self::write_script(&dir) {
            Some(browser) => Some(Self { dir, browser }),
            None => {
                let _ = std::fs::remove_dir_all(&dir);
                None
            }
        }
    }

    /// Unix: Claude Code runs `BROWSER` as a program with the page as its one argument (no shell).
    /// The script finds its folder from `$0`, so no path is written into it.
    #[cfg(unix)]
    fn write_script(dir: &std::path::Path) -> Option<String> {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let script = dir.join("open-sign-in-page.sh");
        let path = script.to_str()?.to_owned();
        if !plain_path(&path) {
            return None;
        }
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o700)
            .open(&script)
            .ok()?;
        file.write_all(
            b"#!/bin/sh\n# GOAT sign-in: keeps the page Claude Code asks to open; opens nothing.\ndir=${0%/*}\nprintf '%s' \"$1\" > \"$dir/url.tmp\" && mv -f \"$dir/url.tmp\" \"$dir/url\"\n",
        )
        .ok()?;
        Some(path)
    }

    /// Windows: Claude Code runs `BROWSER` as a quoted program followed by arguments, with the page
    /// appended as one more argument (`"` written as `%22`). PowerShell `-File` hands it to the
    /// script as a literal string in `$args`, never as code; the script finds its folder from
    /// `$PSScriptRoot`. Both paths must be [plain_path] apart from the spaces of a quoted path. The
    /// page is the CLI's own percent-encoded URL; a launch that altered it leaves a page
    /// [valid_sign_in_url] refuses, and the printed page is offered after the grace.
    #[cfg(windows)]
    fn write_script(dir: &std::path::Path) -> Option<String> {
        let root = std::env::var("SystemRoot").ok()?;
        let powershell =
            std::path::Path::new(&root).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
        if !powershell.is_file() {
            return None;
        }
        let script = dir.join("open-sign-in-page.ps1");
        let (powershell, path) = (powershell.to_str()?.to_owned(), script.to_str()?.to_owned());
        if ![&powershell, &path]
            .iter()
            .all(|p| plain_path(&p.replace(' ', "")))
        {
            return None;
        }
        std::fs::write(
            &script,
            "# GOAT sign-in: keeps the page Claude Code asks to open; opens nothing.\r\n$tmp = Join-Path $PSScriptRoot 'url.tmp'\r\n[System.IO.File]::WriteAllText($tmp, ($args -join ' '))\r\nMove-Item -LiteralPath $tmp -Destination (Join-Path $PSScriptRoot 'url') -Force\r\n",
        )
        .ok()?;
        Some(format!(
            "\"{powershell}\" -NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -File \"{path}\""
        ))
    }

    #[cfg(not(any(unix, windows)))]
    fn write_script(_dir: &std::path::Path) -> Option<String> {
        None
    }

    /// The page the script kept, when it is a valid sign-in page.
    fn url(&self) -> Option<String> {
        use std::io::Read;
        let mut text = String::new();
        std::fs::File::open(self.dir.join("url"))
            .ok()?
            .take(MAX_SIGN_IN_URL_BYTES as u64 + 1)
            .read_to_string(&mut text)
            .ok()?;
        let url = text.trim();
        valid_sign_in_url(url).then(|| url.to_owned())
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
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

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    #[test]
    fn the_capture_script_keeps_the_page_it_is_given_and_goes_with_its_flow() {
        let capture = super::Capture::new().expect("a capture script");
        let page = "https://claude.com/cai/oauth/authorize?code=true&redirect_uri=http%3A%2F%2Flocalhost%3A1%2Fcallback&state=s";
        let status = std::process::Command::new(&capture.browser)
            .arg(page)
            .status()
            .unwrap();
        assert!(status.success());
        assert_eq!(capture.url().as_deref(), Some(page));
        let dir = capture.dir.clone();
        drop(capture);
        assert!(!dir.exists(), "the folder goes with the flow");
    }

    #[test]
    fn only_claude_and_anthropic_https_pages_are_offered() {
        use super::{line_sign_in_url, valid_sign_in_url};
        for good in [
            "https://claude.com/cai/oauth/authorize?code=true&x=%2F",
            "https://claude.ai/oauth/authorize?a=1",
            "https://console.anthropic.com/oauth/authorize",
            "https://platform.claude.com/oauth/code/callback",
        ] {
            assert!(valid_sign_in_url(good), "{good}");
        }
        for bad in [
            "http://claude.com/oauth",
            "https://user:pw@claude.com/oauth",
            "https://claude.com@evil.test/oauth",
            "https://claude.com:8443/oauth",
            "https://evilclaude.com/oauth",
            "https://claude.com.evil.test/oauth",
            "https://claude.example.test/oauth",
            "https://claude.com/a b",
            "https://claude.com/\"x",
            "https://claude.com/x\u{7f}",
            "https:///oauth",
        ] {
            assert!(!valid_sign_in_url(bad), "{bad}");
        }
        let long = format!(
            "https://claude.com/{}",
            "a".repeat(super::MAX_SIGN_IN_URL_BYTES)
        );
        assert!(!valid_sign_in_url(&long));
        let osc8 = "visit: \x1b]8;;https://claude.com/cai/oauth/authorize?a=1\x07https://claude.com/cai/oauth/authorize?a=1\x1b]8;;\x07\r";
        assert_eq!(
            line_sign_in_url(osc8).as_deref(),
            Some("https://claude.com/cai/oauth/authorize?a=1")
        );
        assert_eq!(
            line_sign_in_url("see https://claude.com/x."),
            Some("https://claude.com/x".into())
        );
        assert_eq!(line_sign_in_url("docs at https://example.com/claude"), None);
    }

    #[test]
    fn output_is_measured_in_utf16_units_like_v1() {
        let mut transcript = String::new();
        assert_eq!(super::append_output(&mut transcript, "a😀"), 3);
        let filler = "x".repeat(super::TRANSCRIPT_CHARS - 1);
        assert_eq!(
            super::append_output(&mut transcript, &filler),
            filler.len() as u64
        );
        // 3 + 16,383 units: the oldest whole characters go until 16,384 units remain.
        assert_eq!(
            transcript.encode_utf16().count(),
            super::TRANSCRIPT_CHARS - 1
        );
        assert!(transcript.starts_with('x'));
        let mut emoji = "😀".repeat(super::TRANSCRIPT_CHARS / 2);
        emoji.push('z');
        super::append_output(&mut transcript, &emoji);
        assert!(transcript.encode_utf16().count() <= super::TRANSCRIPT_CHARS);
        assert!(transcript.ends_with('z'));
        assert!(!transcript.starts_with('\u{FFFD}'), "no character is split");
    }
}

/// RFC 3339 time `after` from now (UTC).
fn chrono_like_now_plus(after: Duration) -> String {
    crate::util::rfc3339_after(after)
}

#[cfg(unix)]
mod pty {
    //! A pseudo-terminal running one CLI command as its own session leader (so a kill reaches
    //! everything it started), with the driver's environment rules.

    use std::fs::File;
    use std::io::{Read, Write};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command, Stdio};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    use crate::launch::LaunchOptions;

    pub struct Terminal {
        master: Arc<File>,
        child: Mutex<Child>,
        pid: i32,
        /// The command was reaped: its process group id may belong to someone else now.
        reaped: Arc<AtomicBool>,
    }

    pub struct Reader(Arc<File>);

    impl Reader {
        /// Blocking read; 0 or an error once the command and everything holding the terminal
        /// have exited.
        pub fn read(&self, buffer: &mut [u8]) -> std::io::Result<usize> {
            (&*self.0).read(buffer)
        }
    }

    impl Terminal {
        pub fn spawn(
            launch: &LaunchOptions,
            args: &[&str],
            extra_env: &[(&str, String)],
        ) -> std::io::Result<Self> {
            let mut master: libc::c_int = -1;
            let mut slave: libc::c_int = -1;
            let mut size = libc::winsize {
                ws_row: 24,
                ws_col: 80,
                ws_xpixel: 0,
                ws_ypixel: 0,
            };
            // openpty never sets close-on-exec, so the pair is made and marked under the host's spawn
            // lock (goat2_engine_api::spawn_guard): no guarded spawn on another thread inherits the
            // login terminal in between.
            let (master, slave) = goat2_engine_api::spawn_guard::create_locked(|| {
                // SAFETY: out-pointers to locals; no name buffer or termios requested. The size goes
                // as a raw pointer: libc declares it `*mut` on macOS and `*const` on Linux, and `*mut`
                // coerces to both (a `&mut` would trip clippy's unnecessary_mut_passed on Linux).
                let opened = unsafe {
                    libc::openpty(
                        &mut master,
                        &mut slave,
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                        &raw mut size,
                    )
                };
                if opened != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                // SAFETY: openpty returned two open descriptors that nothing else owns.
                let pair = unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
                for fd in [pair.0.as_raw_fd(), pair.1.as_raw_fd()] {
                    // SAFETY: fcntl on an owned descriptor.
                    if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                }
                Ok(pair)
            })?;
            // What the person types is not echoed back by the terminal (a secret); the CLI shows
            // only what it prints itself.
            // SAFETY: termios read and write on an owned descriptor.
            unsafe {
                let mut termios: libc::termios = std::mem::zeroed();
                if libc::tcgetattr(slave.as_raw_fd(), &mut termios) == 0 {
                    termios.c_lflag &= !(libc::ECHO | libc::ECHONL);
                    libc::tcsetattr(slave.as_raw_fd(), libc::TCSANOW, &termios);
                }
            }
            let mut command = Command::new(&launch.binary);
            command.args(args);
            goat2_engine_api::process::scrub_host_runtime_env(&mut command);
            let (removed, set) = crate::probe::cli_env(launch);
            for name in removed {
                command.env_remove(name);
            }
            for (key, value) in set {
                command.env(key, value);
            }
            command.env("TERM", "xterm-256color");
            for (key, value) in extra_env {
                command.env(key, value);
            }
            goat2_engine_api::node_inspector::remove_inspector_node_options(&mut command, true);
            command
                .stdin(Stdio::from(slave.try_clone()?))
                .stdout(Stdio::from(slave.try_clone()?))
                .stderr(Stdio::from(slave));
            // Kept as a pre_exec hook (allowlisted, scripts/lib/ratchet-source.ts): a sign-in CLI needs the terminal as its
            // controlling terminal, which takes setsid + TIOCSCTTY in the child, and std has no spawn option for either.
            // The hook makes std fork, and on macOS a fork while another host thread is inside a libSystem initializer can
            // kill the child before exec (goat2-engine-acp `process.rs`). Accepted: this runs only when a person signs in
            // to Claude, and a killed child shows as a failed sign-in they can retry.
            // SAFETY: only async-signal-safe calls between fork and exec.
            unsafe {
                command.pre_exec(|| {
                    if libc::setsid() < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    if libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
            // Under the host's spawn lock (goat2_engine_api::spawn_guard); the pre_exec hook runs in the
            // forked child and never touches the lock.
            let child = goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn())?;
            // The parent's copies of the terminal's other end close with `command`.
            drop(command);
            let pid = child.id() as i32;
            Ok(Self {
                master: Arc::new(File::from(master)),
                child: Mutex::new(child),
                pid,
                reaped: Arc::new(AtomicBool::new(false)),
            })
        }

        pub fn reader(&self) -> Reader {
            Reader(self.master.clone())
        }

        pub fn write(&self, data: &[u8]) -> std::io::Result<()> {
            let mut master = &*self.master;
            master.write_all(data)?;
            master.flush()
        }

        pub fn resize(&self, cols: u16, rows: u16) -> std::io::Result<()> {
            let size = libc::winsize {
                ws_row: rows,
                ws_col: cols,
                ws_xpixel: 0,
                ws_ypixel: 0,
            };
            // SAFETY: TIOCSWINSZ with a valid winsize on an owned descriptor.
            if unsafe { libc::ioctl(self.master.as_raw_fd(), libc::TIOCSWINSZ as _, &size) } != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        }

        /// The exit code once the command exited (inner None when a signal ended it).
        pub fn try_wait(&self) -> Option<Option<i32>> {
            let mut child = self.child.lock().ok()?;
            match child.try_wait() {
                Ok(Some(status)) => {
                    self.reaped.store(true, Ordering::SeqCst);
                    Some(status.code())
                }
                Ok(None) => None,
                Err(_) => {
                    self.reaped.store(true, Ordering::SeqCst);
                    Some(None)
                }
            }
        }

        /// TERM, then KILL, to the command's whole session.
        pub fn kill(&self) {
            // Once reaped, the group id may name another process group: nothing is sent.
            if self.reaped.load(Ordering::SeqCst) {
                return;
            }
            // SAFETY: signals to the process group this terminal's command leads.
            unsafe {
                libc::kill(-self.pid, libc::SIGTERM);
            }
            let pid = self.pid;
            let reaped = self.reaped.clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_secs(2));
                if reaped.load(Ordering::SeqCst) {
                    return;
                }
                // SAFETY: as above; the command has not been reaped, so the group is still its.
                unsafe {
                    libc::kill(-pid, libc::SIGKILL);
                }
            });
        }
    }

    impl Drop for Terminal {
        fn drop(&mut self) {
            if let Ok(mut child) = self.child.lock() {
                if matches!(child.try_wait(), Ok(None)) {
                    // SAFETY: as in `kill`.
                    unsafe {
                        libc::kill(-self.pid, libc::SIGKILL);
                    }
                    let _ = child.wait();
                }
                // Reaped here or before: a delayed SIGKILL from `kill` must not reach a reused
                // process group id.
                self.reaped.store(true, Ordering::SeqCst);
            }
        }
    }
}

#[cfg(windows)]
mod pty {
    //! The Windows pseudo console ([goat2_engine_api::conpty]) running one CLI command in its own
    //! job, with the driver's environment rules: the environment is the one the Unix spawn's
    //! `Command` would give the child, and `claude` resolves as the driver's other spawns
    //! resolve it (an npm shim to the package's `claude.exe`, the native installer's folder).

    use std::ffi::OsString;

    use goat2_engine_api::conpty;

    use crate::launch::LaunchOptions;

    pub use conpty::Reader;

    pub struct Terminal(conpty::Terminal);

    impl Terminal {
        pub fn spawn(
            launch: &LaunchOptions,
            args: &[&str],
            extra_env: &[(&str, String)],
        ) -> std::io::Result<Self> {
            // The environment the Unix spawn's Command would give the child: the host's variables
            // without host session, identity and runtime wiring, then the instance's and BROWSER.
            let (removed, set) = crate::probe::cli_env(launch);
            let mut env: Vec<(String, String)> = std::env::vars()
                .filter(|(name, _)| {
                    !removed
                        .iter()
                        .any(|r| r.to_str().is_some_and(|r| r.eq_ignore_ascii_case(name)))
                        && !goat2_engine_api::process::is_host_runtime_env_key(name)
                        && !name.eq_ignore_ascii_case("ELECTRON_RUN_AS_NODE")
                })
                .collect();
            for (key, value) in &set {
                conpty::set_env(&mut env, key, value);
            }
            for (key, value) in extra_env {
                conpty::set_env(&mut env, key, value);
            }
            conpty::drop_inspector_node_options(&mut env);
            let path = env
                .iter()
                .rev()
                .find(|(k, _)| k.eq_ignore_ascii_case("PATH"))
                .map(|(_, v)| OsString::from(v));
            let program = crate::process::resolve_program(&launch.binary, path.as_deref(), None)?;
            let args: Vec<OsString> = args.iter().map(OsString::from).collect();
            conpty::Terminal::spawn(&conpty::Spawn {
                program: &program,
                args: &args,
                env: &env,
                cwd: None,
                cols: 80,
                rows: 24,
            })
            .map(Self)
        }

        pub fn reader(&self) -> Reader {
            self.0.reader()
        }

        pub fn write(&self, data: &[u8]) -> std::io::Result<()> {
            self.0.write(data)
        }

        pub fn resize(&self, cols: u16, rows: u16) -> std::io::Result<()> {
            self.0.resize(cols, rows)
        }

        pub fn try_wait(&self) -> Option<Option<i32>> {
            self.0.try_wait()
        }

        pub fn kill(&self) {
            self.0.kill();
        }
    }
}
