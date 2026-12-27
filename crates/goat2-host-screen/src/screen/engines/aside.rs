//! Aside as an agent tab engine through its official CLI: one long-lived `aside mcp` server per
//! host (started on first use, never per call), driven through its `repl` tool, whose JavaScript
//! scope persists between calls.
//!
//! Readiness is checked the first time a tab needs Aside, within [DIAGNOSIS_BUDGET]: the CLI is
//! missing (`not_installed`), the app is closed (`not_running`), the CLI is signed out
//! (`not_signed_in`), or no answer came in time (`busy`). A ready answer is kept until a call
//! fails; any other answer is checked again after [RECHECK_AFTER].
//!
//! Served operations: open, navigate, back and forward, reload, close, status and read_page.
//! Every other operation is refused with `unsupported_op` and never sent to another engine.
//! Secrets are never typed into Aside from here.
//!
//! The live browser policy fails closed: with agent access off every call but close is refused
//! (`blocked_host`), a blocked host is refused before an open or navigate, and a tab whose page
//! lands on a blocked host is closed. Returned url, title and text are redacted.

use super::mcp_stdio::{BoxedReader, BoxedWriter, McpError, McpStdio};
use super::port::ExternalTabEngine;
use crate::direct_cdp::redact::{redact_observed_text, redact_url};
use crate::screen::headless_browser::request_tab;
use crate::screen::relay::TabSend;
use crate::screen::tabs::agent_url;
use async_trait::async_trait;
use goat2_contracts::blocked_browser_hosts::url_is_blocked;
use goat2_contracts::screen_relay::{
    ScreenBrowserPolicy, ScreenRelayTabId, ScreenRelayThreadKey, ScreenRelayValue,
    ScreenTabHistoryDirection, ScreenTabOutcome, ScreenTabRef, ScreenTabRefusalReason,
    ScreenTabRequest, ScreenTabUnknownReason,
};
use goat2_contracts::{BrowserEngine, EngineDiagnosis, EngineDiagnosisState, ThreadId};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::time::Instant;

/// Longest one warm readiness check may take (PRD performance budget).
pub const DIAGNOSIS_BUDGET: Duration = Duration::from_secs(2);
/// Longest a cold-start readiness check (spawning `aside mcp` + handshake + first probe) may take.
pub const COLD_DIAGNOSIS_BUDGET: Duration = Duration::from_secs(6);
/// How long a not-ready answer is kept before the next tab checks again.
pub const RECHECK_AFTER: Duration = Duration::from_secs(30);

const REPL_TITLE: &str = "GOAT agent tab";
const READY_PROBE: &str = "console.log('ASIDE_READY')";
/// Start of the line a script prints its result on; each call adds its own random suffix, so
/// page output mixed into the tool text cannot forge a result.
const RESULT_MARK: &str = "GOAT_RESULT_";
/// Strict UTF-8 JSON byte budget inside the evaluated JS helper, leaving ~4 KiB headroom below
/// external REPL stdout ceilings (32 KiB) so output is never truncated mid-JSON.
const MAX_RESULT_JSON_BYTES: usize = 28 * 1024;
const TAB_ID_PREFIX: &str = "aside-";
const READ_PAGE_DEFAULT_CHARS: usize = 20_000;
const READ_PAGE_MAX_CHARS: usize = 200_000;
const MAX_TABS: usize = 1024;
/// Longest page url and title an engine answer keeps (characters).
const MAX_PAGE_URL_CHARS: usize = 8 * 1024;
const MAX_PAGE_TITLE_CHARS: usize = 1024;

/// Why `aside mcp` could not start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchError {
    NotInstalled,
    Failed,
    /// Agents could have changed it, and the Vault fence is on.
    Refused,
}

/// A started `aside mcp` server: its stdout, its stdin and the child that ends with them (dropping
/// it ends the process, and on Windows its process tree).
pub struct AsideTransport {
    pub reader: BoxedReader,
    pub writer: BoxedWriter,
    pub child: Option<goat2_engine_api::spawn_guard::OwnedChild>,
}

/// Starts `aside mcp` servers (the real CLI, or a fake in tests).
pub trait AsideLauncher: Send + Sync {
    fn launch(&self) -> Result<AsideTransport, LaunchError>;
}

/// The installed Aside CLI.
#[derive(Debug, Default)]
pub struct AsideCli;

impl AsideCli {
    /// The `aside` executable: on PATH, or where the Aside installer puts it (`~/.local/bin`),
    /// or in Homebrew's folders (a packaged app's PATH often lacks all of these).
    pub fn find() -> Option<PathBuf> {
        let exe = if cfg!(windows) { "aside.exe" } else { "aside" };
        let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
            .map(|p| goat2_engine_api::path_env::split_paths(&p).collect())
            .unwrap_or_default();
        if let Some(home) = goat2_engine_api::home::host_home() {
            dirs.push(home.join(".local").join("bin"));
        }
        dirs.push(PathBuf::from("/opt/homebrew/bin"));
        dirs.push(PathBuf::from("/usr/local/bin"));
        dirs.into_iter().map(|d| d.join(exe)).find(|p| p.is_file())
    }
}

impl AsideLauncher for AsideCli {
    fn launch(&self) -> Result<AsideTransport, LaunchError> {
        use goat2_engine_api::spawn_guard::NoConsoleWindow as _;
        let program = Self::find().ok_or(LaunchError::NotInstalled)?;
        // It drives the person's own browser, so it cannot run behind the Vault fence.
        let (program, first) =
            goat2_host_kit::fenced_start::unfenced_blocking(&program).map_err(|error| {
                tracing::warn!(%error, "aside is not used while the Vault fence is on");
                LaunchError::Refused
            })?;
        let mut command = tokio::process::Command::new(program);
        command
            .args(first)
            .arg("mcp")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .no_console_window();
        goat2_engine_api::process::scrub_host_runtime_env(command.as_std_mut());
        // Spawn lock, no console window, kill on drop and (Windows) a job for the whole tree.
        let mut child =
            goat2_engine_api::spawn_guard::OwnedChild::spawn(&mut command).map_err(|e| match e
                .kind()
            {
                std::io::ErrorKind::NotFound => LaunchError::NotInstalled,
                _ => LaunchError::Failed,
            })?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(LaunchError::Failed);
        };
        Ok(AsideTransport {
            reader: Box::new(stdout),
            writer: Box::new(stdin),
            child: Some(child),
        })
    }
}

struct Session {
    client: McpStdio,
    epoch: u64,
    _child: Option<goat2_engine_api::spawn_guard::OwnedChild>,
}

enum SessionError {
    NotInstalled,
    NoReplTool,
    Launch,
    /// [LaunchError::Refused].
    Refused,
    Mcp(McpError),
}

struct Checked {
    at: Instant,
    diagnosis: EngineDiagnosis,
}

/// What one repl call produced.
enum Ran {
    /// The script's result, and the session epoch it ran in.
    Value(Value, u64),
    /// The tab is not in the repl's scope any more (closed, or the repl restarted).
    Gone,
    Refused(ScreenTabRefusalReason),
    /// The script threw: it may have changed the page.
    Threw,
    NotSent,
    NoAnswer,
}

/// The Aside engine on this machine.
pub struct AsideEngine {
    device: String,
    launcher: Arc<dyn AsideLauncher>,
    warm_budget: Duration,
    cold_budget: Duration,
    session: tokio::sync::Mutex<Option<Session>>,
    epochs: AtomicU64,
    checked: Mutex<Option<Checked>>,
    /// (thread key, tab id) -> the session epoch that opened it.
    tabs: Mutex<HashMap<(String, String), u64>>,
    policy: Mutex<ScreenBrowserPolicy>,
}

impl std::fmt::Debug for AsideEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AsideEngine")
            .field("device", &self.device)
            .finish()
    }
}

impl AsideEngine {
    pub fn new(device: impl Into<String>, launcher: Arc<dyn AsideLauncher>) -> Self {
        Self::with_budgets(device, launcher, DIAGNOSIS_BUDGET, COLD_DIAGNOSIS_BUDGET)
    }

    pub fn with_budget(
        device: impl Into<String>,
        launcher: Arc<dyn AsideLauncher>,
        budget: Duration,
    ) -> Self {
        Self::with_budgets(device, launcher, budget, budget)
    }

    pub fn with_budgets(
        device: impl Into<String>,
        launcher: Arc<dyn AsideLauncher>,
        warm_budget: Duration,
        cold_budget: Duration,
    ) -> Self {
        Self {
            device: device.into(),
            launcher,
            warm_budget,
            cold_budget,
            session: tokio::sync::Mutex::new(None),
            epochs: AtomicU64::new(0),
            checked: Mutex::new(None),
            tabs: Mutex::new(HashMap::new()),
            policy: Mutex::new(ScreenBrowserPolicy {
                generation: 0,
                agent_access: true,
                blocked_browser_hosts: Vec::new(),
                capture_redaction: None,
            }),
        }
    }

    fn policy(&self) -> ScreenBrowserPolicy {
        self.policy
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Why a script result's page is one no agent tab may stay on (see [page_refusal]).
    fn landed_refusal(&self, value: &Value) -> Option<ScreenTabRefusalReason> {
        page_refusal(&self.policy(), value.get("url").and_then(Value::as_str))
    }

    /// Closes a tab the agent must not keep (best effort: the refusal stands either way).
    async fn close_quietly(&self, id: &str, epoch: u64, deadline: Instant) {
        let body = format!(
            "const tab = __goatTabs.get({id});\nif (tab) {{ await closeTab(tab); __goatTabs.delete({id}); }}\nconsole.log(__goatMark + '{{}}');",
            id = js(id),
        );
        let _ = self.run(&body, deadline, Some(epoch)).await;
    }

    fn checked(&self) -> MutexGuard<'_, Option<Checked>> {
        self.checked.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn tabs(&self) -> MutexGuard<'_, HashMap<(String, String), u64>> {
        self.tabs.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Readiness, from a recent check or a new one. Cold starts (no live `aside mcp` session yet)
    /// use `cold_budget`; warm checks and lock contention stay bounded by `warm_budget`.
    pub async fn diagnose(&self) -> EngineDiagnosis {
        if let Some(checked) = self.checked().as_ref()
            && (checked.diagnosis.state == EngineDiagnosisState::Ready
                || checked.at.elapsed() < RECHECK_AFTER)
        {
            return checked.diagnosis.clone();
        }
        let started = Instant::now();
        let lock_deadline = started + self.warm_budget;
        let state = match tokio::time::timeout_at(lock_deadline, self.session.lock()).await {
            Err(_) => (EngineDiagnosisState::Busy, NEXT_BUSY),
            Ok(mut slot) => {
                let cold = slot.is_none();
                let (budget, busy_next) = if cold {
                    (self.cold_budget, NEXT_BUSY_COLD)
                } else {
                    (self.warm_budget, NEXT_BUSY)
                };
                self.probe(&mut slot, started + budget, busy_next).await
            }
        };
        self.remember(state.0, state.1)
    }

    async fn probe(
        &self,
        slot: &mut Option<Session>,
        deadline: Instant,
        busy_next: &'static str,
    ) -> (EngineDiagnosisState, &'static str) {
        if let Err(error) = self.ensure_session(slot, deadline).await {
            *slot = None;
            return match error {
                SessionError::NotInstalled => (EngineDiagnosisState::NotInstalled, NEXT_INSTALL),
                SessionError::NoReplTool => (EngineDiagnosisState::NotInstalled, NEXT_UPDATE),
                SessionError::Launch => (EngineDiagnosisState::NotRunning, NEXT_OPEN),
                SessionError::Refused => (EngineDiagnosisState::NotRunning, NEXT_FENCED),
                SessionError::Mcp(McpError::Timeout) => (EngineDiagnosisState::Busy, busy_next),
                SessionError::Mcp(McpError::Rpc(text)) => classify(&text),
                SessionError::Mcp(_) => (EngineDiagnosisState::NotRunning, NEXT_OPEN),
            };
        }
        let Some(session) = slot.as_mut() else {
            return (EngineDiagnosisState::NotRunning, NEXT_OPEN);
        };
        let probe = json!({"title": REPL_TITLE, "code": READY_PROBE});
        match session.client.call_tool("repl", probe, deadline).await {
            Ok(out) if !out.is_error && out.text.trim() == "ASIDE_READY" => {
                (EngineDiagnosisState::Ready, "")
            }
            Ok(out) => classify(&out.text),
            Err(McpError::Rpc(text)) => classify(&text),
            Err(McpError::Timeout) => (EngineDiagnosisState::Busy, busy_next),
            Err(McpError::NotSent | McpError::Closed | McpError::Protocol(_)) => {
                *slot = None;
                (EngineDiagnosisState::NotRunning, NEXT_OPEN)
            }
        }
    }

    fn remember(&self, state: EngineDiagnosisState, next_step: &str) -> EngineDiagnosis {
        let diagnosis = EngineDiagnosis {
            device: self.device.clone(),
            engine: BrowserEngine::Aside,
            state,
            next_step: (!next_step.is_empty()).then(|| next_step.to_owned()),
            checked_at: crate::util::now_rfc3339(),
        };
        *self.checked() = Some(Checked {
            at: Instant::now(),
            diagnosis: diagnosis.clone(),
        });
        diagnosis
    }

    /// Forgets a ready answer after a failed call, so the next tab checks again.
    fn forget_ready(&self) {
        let mut checked = self.checked();
        if checked
            .as_ref()
            .is_some_and(|c| c.diagnosis.state == EngineDiagnosisState::Ready)
        {
            *checked = None;
        }
    }

    async fn ensure_session(
        &self,
        slot: &mut Option<Session>,
        deadline: Instant,
    ) -> Result<(), SessionError> {
        if slot.is_some() {
            return Ok(());
        }
        // With a Vault fence it looks at the program's files.
        let launcher = self.launcher.clone();
        let launched = goat2_host_kit::fenced_start::off_the_runtime(move || Ok(launcher.launch()));
        let launched = launched.await.map_err(|_| SessionError::Launch)?;
        let transport = launched.map_err(|e| match e {
            LaunchError::NotInstalled => SessionError::NotInstalled,
            LaunchError::Failed => SessionError::Launch,
            LaunchError::Refused => SessionError::Refused,
        })?;
        let mut client = McpStdio::new(transport.reader, transport.writer);
        let tools = client
            .initialize("goat", deadline)
            .await
            .map_err(SessionError::Mcp)?;
        if !tools.iter().any(|t| t == "repl") {
            return Err(SessionError::NoReplTool);
        }
        *slot = Some(Session {
            client,
            epoch: self.epochs.fetch_add(1, Ordering::SeqCst) + 1,
            _child: transport.child,
        });
        Ok(())
    }

    /// Runs one script. `epoch` is the session a tab belongs to: a call on a tab from an ended
    /// session is refused, never run in a new one.
    async fn run(&self, body: &str, deadline: Instant, epoch: Option<u64>) -> Ran {
        let Ok(mut slot) = tokio::time::timeout_at(deadline, self.session.lock()).await else {
            return Ran::NotSent;
        };
        // Starting `aside mcp` gets the cold budget, never the caller's whole deadline: nothing has
        // reached a page yet, so the next engine can still serve the open.
        let cold_deadline = deadline.min(Instant::now() + self.cold_budget);
        if epoch.is_none() && self.ensure_session(&mut slot, cold_deadline).await.is_err() {
            *slot = None;
            self.forget_ready();
            return Ran::Refused(ScreenTabRefusalReason::Unavailable);
        }
        let Some(session) = slot.as_mut() else {
            return Ran::Refused(ScreenTabRefusalReason::Disconnected);
        };
        if epoch.is_some_and(|e| e != session.epoch) {
            return Ran::Refused(ScreenTabRefusalReason::Disconnected);
        }
        let ran_in = session.epoch;
        let mark = format!("{RESULT_MARK}{} ", uuid::Uuid::new_v4().simple());
        let code = format!(
            concat!(
                "await (async () => {{\n",
                "const __goatTabs = (globalThis.__goatTabs ??= new Map());\n",
                "const __goatMark = {mark};\n",
                "const __goatMaxBytes = {max_bytes};\n",
                "const __goatEnc = typeof TextEncoder === 'function' ? new TextEncoder() : null;\n",
                "const __goatBytes = (s) => {{\n",
                "  if (__goatEnc) return __goatEnc.encode(s).length;\n",
                "  let n = 0;\n",
                "  for (let i = 0; i < s.length; i++) {{\n",
                "    const c = s.charCodeAt(i);\n",
                "    if (c < 0x80) n += 1;\n",
                "    else if (c < 0x800) n += 2;\n",
                "    else if (c >= 0xd800 && c <= 0xdbff && i + 1 < s.length) {{ n += 4; i++; }}\n",
                "    else n += 3;\n",
                "  }}\n",
                "  return n;\n",
                "}};\n",
                "const __goatSlice = (s, n) => {{\n",
                "  if (n <= 0) return '';\n",
                "  if (n >= s.length) return s;\n",
                "  const c = s.charCodeAt(n - 1);\n",
                "  if (c >= 0xd800 && c <= 0xdbff) n -= 1;\n",
                "  return s.slice(0, n);\n",
                "}};\n",
                "const __goatFitStr = (obj, key, cap) => {{\n",
                "  const orig = obj[key];\n",
                "  if (typeof orig !== 'string') return;\n",
                "  let hi = Math.min(orig.length, cap ?? orig.length);\n",
                "  obj[key] = __goatSlice(orig, hi);\n",
                "  if (__goatBytes(JSON.stringify(obj)) <= __goatMaxBytes) return;\n",
                "  let lo = 0;\n",
                "  while (lo < hi) {{\n",
                "    const mid = (lo + hi + 1) >> 1;\n",
                "    obj[key] = __goatSlice(orig, mid);\n",
                "    if (__goatBytes(JSON.stringify(obj)) <= __goatMaxBytes) lo = mid;\n",
                "    else hi = mid - 1;\n",
                "  }}\n",
                "  obj[key] = __goatSlice(orig, lo);\n",
                "}};\n",
                "const out = async (t, extra = {{}}) => {{\n",
                "  const p = {{ url: String(t.url() ?? ''), title: String((await t.title()) ?? ''), ...extra }};\n",
                "  let raw = JSON.stringify(p);\n",
                "  if (__goatBytes(raw) > __goatMaxBytes) {{\n",
                "    p.truncated = true;\n",
                // Title and url first: a long one must not take the room the page text pages through.
                "    p.title = __goatSlice(p.title, {max_title});\n",
                "    p.url = __goatSlice(p.url, {max_url});\n",
                "    if (__goatBytes(JSON.stringify(p)) > __goatMaxBytes) __goatFitStr(p, 'text', __goatMaxBytes);\n",
                "    for (const k of Object.keys(p)) {{\n",
                "      if (k === 'url' || k === 'title' || k === 'text') continue;\n",
                "      if (__goatBytes(JSON.stringify(p)) <= __goatMaxBytes) break;\n",
                "      if (typeof p[k] === 'string') __goatFitStr(p, k, __goatMaxBytes);\n",
                "    }}\n",
                "    if (__goatBytes(JSON.stringify(p)) > __goatMaxBytes) __goatFitStr(p, 'title', {max_title});\n",
                "    if (__goatBytes(JSON.stringify(p)) > __goatMaxBytes) __goatFitStr(p, 'url', {max_url});\n",
                "    raw = JSON.stringify(p);\n",
                "    if (__goatBytes(raw) > __goatMaxBytes) {{\n",
                "      const fb = {{ url: '', title: '', truncated: true }};\n",
                "      if (typeof p.url === 'string') {{ fb.url = p.url; __goatFitStr(fb, 'url', {max_url}); }}\n",
                "      if (typeof p.title === 'string') {{ fb.title = p.title; __goatFitStr(fb, 'title', {max_title}); }}\n",
                "      raw = JSON.stringify(fb);\n",
                "    }}\n",
                "  }}\n",
                "  console.log(__goatMark + raw);\n",
                "}};\n",
                "{body}\n",
                "}})();"
            ),
            mark = js(&mark),
            max_bytes = MAX_RESULT_JSON_BYTES,
            max_title = MAX_PAGE_TITLE_CHARS,
            max_url = MAX_PAGE_URL_CHARS,
            body = body,
        );
        match session
            .client
            .call_tool("repl", json!({"title": REPL_TITLE, "code": code}), deadline)
            .await
        {
            Ok(out) if !out.is_error => match parse_result(&out.text, &mark) {
                Some(value) if value.get("gone") == Some(&Value::Bool(true)) => Ran::Gone,
                Some(value) => Ran::Value(value, ran_in),
                None => Ran::NoAnswer,
            },
            Ok(out) => {
                if aside_unavailable(&out.text) {
                    // Aside itself is not available: nothing ran in a page.
                    self.forget_ready();
                    Ran::Refused(ScreenTabRefusalReason::Unavailable)
                } else {
                    Ran::Threw
                }
            }
            // The server refused the call before running it.
            Err(McpError::Rpc(_)) => Ran::Refused(ScreenTabRefusalReason::Unavailable),
            // The request never reached the server (it exited): nothing ran, the session is over.
            Err(McpError::NotSent) => {
                *slot = None;
                self.forget_ready();
                Ran::NotSent
            }
            Err(McpError::Timeout) => Ran::NoAnswer,
            Err(McpError::Closed | McpError::Protocol(_)) => {
                *slot = None;
                self.forget_ready();
                Ran::NoAnswer
            }
        }
    }

    /// Serves one request (see the module docs for which).
    pub async fn send(
        &self,
        thread_key: &ScreenRelayThreadKey,
        request: ScreenTabRequest,
        deadline: Instant,
    ) -> TabSend {
        if let ScreenTabRequest::Open { url } = &request {
            let Some(plain) = agent_page_url(url.as_str()) else {
                return refused(ScreenTabRefusalReason::RestrictedUrl);
            };
            let policy = self.policy();
            if blocked_by(&policy, &plain) || blocked_by(&policy, url.as_str()) {
                return refused(ScreenTabRefusalReason::BlockedHost);
            }
            return self.open(thread_key, &plain, deadline).await;
        }
        let Some(tab) = request_tab(&request) else {
            return refused(ScreenTabRefusalReason::UnsupportedOp);
        };
        if tab.thread_id.as_str() != thread_key.as_str() {
            return refused(ScreenTabRefusalReason::NotOwner);
        }
        let key = (
            thread_key.as_str().to_owned(),
            tab.tab_id.as_str().to_owned(),
        );
        let Some(epoch) = self.tabs().get(&key).copied() else {
            return refused(ScreenTabRefusalReason::TabClosed);
        };
        let policy = self.policy();
        let is_close = matches!(request, ScreenTabRequest::Close { .. });
        if !is_close && !policy.agent_access {
            return refused(ScreenTabRefusalReason::BlockedHost);
        }
        if let ScreenTabRequest::Navigate { url, .. } = &request {
            let Some(plain) = agent_page_url(url.as_str()) else {
                return refused(ScreenTabRefusalReason::RestrictedUrl);
            };
            if blocked_by(&policy, &plain) || blocked_by(&policy, url.as_str()) {
                return refused(ScreenTabRefusalReason::BlockedHost);
            }
        }
        let (body, effecting) = match &request {
            ScreenTabRequest::Navigate { url, .. } => (
                format!("await tab.goto({});\nawait out(tab);", js(url.as_str())),
                true,
            ),
            ScreenTabRequest::History { direction, .. } => {
                let step = match direction {
                    ScreenTabHistoryDirection::Back => "goBack",
                    ScreenTabHistoryDirection::Forward => "goForward",
                };
                (
                    format!(
                        "const moved = await tab.{step}();\nawait out(tab, {{ moved: moved !== null }});"
                    ),
                    true,
                )
            }
            ScreenTabRequest::Reload { .. } => {
                ("await tab.reload();\nawait out(tab);".to_owned(), true)
            }
            ScreenTabRequest::Close { .. } => (
                format!(
                    "await closeTab(tab);\n__goatTabs.delete({id});\nconsole.log(__goatMark + '{{}}');",
                    id = js(&key.1),
                ),
                true,
            ),
            ScreenTabRequest::Status { .. } => ("await out(tab);".to_owned(), false),
            ScreenTabRequest::ReadPage {
                offset, max_chars, ..
            } => {
                let start = offset.unwrap_or(0) as usize;
                let limit = max_chars
                    .map_or(READ_PAGE_DEFAULT_CHARS, |m| m as usize)
                    .min(READ_PAGE_MAX_CHARS);
                // Extract raw text in page context, then slice by code point in REPL scope so
                // hostile page JS cannot tamper with Array.from / String prototypes.
                (
                    format!(
                        "const __goatRaw = await tab.evaluate(() => (document.body ? document.body.innerText : ''));\nconst __goatChars = Array.from(String(__goatRaw ?? ''));\nconst __goatTotal = __goatChars.length;\nconst __goatStart = Math.min({start}, __goatTotal);\nconst text = __goatChars.slice(__goatStart, __goatStart + {limit}).join('');\nawait out(tab, {{ text, totalChars: __goatTotal, offset: __goatStart }});"
                    ),
                    false,
                )
            }
            _ => return refused(ScreenTabRefusalReason::UnsupportedOp),
        };
        let body = format!(
            "const tab = __goatTabs.get({id});\nif (!tab) {{ console.log(__goatMark + JSON.stringify({{ gone: true }})); return; }}\n{body}",
            id = js(&key.1),
        );
        match self.run(&body, deadline, Some(epoch)).await {
            Ran::Value(mut value, _) => {
                if is_close {
                    self.tabs().remove(&key);
                } else if let Some(reason) = self.landed_refusal(&value) {
                    self.close_quietly(&key.1, epoch, deadline).await;
                    self.tabs().remove(&key);
                    return refused(reason);
                }
                if matches!(request, ScreenTabRequest::History { .. })
                    && value.get("moved") == Some(&Value::Bool(false))
                {
                    return refused(ScreenTabRefusalReason::NoHistoryEntry);
                }
                let pre_redaction_text_chars = value
                    .get("text")
                    .and_then(Value::as_str)
                    .map(|s| s.chars().count());
                redact_page_fields(&mut value);
                let value = match &request {
                    ScreenTabRequest::ReadPage {
                        max_chars, offset, ..
                    } => read_page_value_with_pre_redaction_chars(
                        value,
                        *offset,
                        *max_chars,
                        pre_redaction_text_chars,
                    ),
                    _ => value,
                };
                ok(None, value)
            }
            Ran::Gone => {
                self.tabs().remove(&key);
                refused(ScreenTabRefusalReason::TabClosed)
            }
            other => unfinished(other, effecting),
        }
    }

    async fn open(
        &self,
        thread_key: &ScreenRelayThreadKey,
        url: &str,
        deadline: Instant,
    ) -> TabSend {
        let id = format!("{TAB_ID_PREFIX}{}", uuid::Uuid::new_v4().simple());
        let Some(tab_id) = ScreenRelayTabId::new(id.clone()) else {
            return refused(ScreenTabRefusalReason::Unavailable);
        };
        // A full table refuses the new tab; a live tab is never forgotten to make room.
        if self.tabs().len() >= MAX_TABS {
            return refused(ScreenTabRefusalReason::TabLimit);
        }
        let body = format!(
            "const tab = await openTab({url});\n__goatTabs.set({id}, tab);\nawait out(tab);",
            url = js(url),
            id = js(&id),
        );
        match self.run(&body, deadline, None).await {
            Ran::Value(mut value, epoch) => {
                if let Some(reason) = self.landed_refusal(&value) {
                    self.close_quietly(&id, epoch, deadline).await;
                    return refused(reason);
                }
                self.tabs()
                    .insert((thread_key.as_str().to_owned(), id), epoch);
                let tab_ref = ScreenTabRef {
                    thread_id: ThreadId::new(thread_key.as_str()),
                    tab_id,
                    generation: 1,
                };
                redact_page_fields(&mut value);
                ok(Some(tab_ref), value)
            }
            Ran::Gone => refused(ScreenTabRefusalReason::Unavailable),
            other => unfinished(other, true),
        }
    }
}

#[async_trait]
impl ExternalTabEngine for AsideEngine {
    fn engine(&self) -> BrowserEngine {
        BrowserEngine::Aside
    }

    async fn diagnose(&self) -> EngineDiagnosis {
        AsideEngine::diagnose(self).await
    }

    async fn send(
        &self,
        thread_key: &ScreenRelayThreadKey,
        request: ScreenTabRequest,
        deadline: Instant,
    ) -> TabSend {
        AsideEngine::send(self, thread_key, request, deadline).await
    }

    async fn apply_browser_policy(&self, policy: ScreenBrowserPolicy) {
        *self.policy.lock().unwrap_or_else(|e| e.into_inner()) = policy;
    }
}

const NEXT_INSTALL: &str =
    "Install Aside from aside.com and open it once; GOAT browser serves tabs until then";
const NEXT_UPDATE: &str = "Update the Aside CLI (aside update) so it serves the repl tool";
const NEXT_OPEN: &str = "Open Aside on this machine; GOAT checks it again on a later tab";
const NEXT_FENCED: &str = "Agents could change the aside program, so GOAT does not use it while the Vault fence is on; use another browser engine";
const NEXT_SIGN_IN: &str =
    "Sign in to Aside (Settings > Account > Devices, or run aside login) on this machine";
const NEXT_BUSY: &str =
    "Aside did not answer within 2 seconds; GOAT checks it again on a later tab";
const NEXT_BUSY_COLD: &str =
    "Aside did not start or answer within 6 seconds; GOAT checks it again on a later tab";

/// Reads the Aside CLI's own messages ("Sign in first: run 'aside login'", "Aside isn't running on
/// this machine", "Start Aside Browser to use the local host"). Anything else reads as not running.
fn classify(text: &str) -> (EngineDiagnosisState, &'static str) {
    let lower = text.to_ascii_lowercase();
    if ["sign in", "aside login", "not logged in", "device login"]
        .iter()
        .any(|w| lower.contains(w))
    {
        (EngineDiagnosisState::NotSignedIn, NEXT_SIGN_IN)
    } else if lower.contains("busy") {
        (EngineDiagnosisState::Busy, NEXT_BUSY)
    } else {
        (EngineDiagnosisState::NotRunning, NEXT_OPEN)
    }
}

/// Whether a failed call's text is the Aside CLI saying Aside itself cannot serve (closed app,
/// offline host, signed-out CLI), so no script ran. Matches the CLI's exact phrases only: a page
/// error that mentions signing in is still a script error that may have changed the page.
fn aside_unavailable(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    [
        "aside isn't running",
        "start aside browser",
        "the remote host is offline",
        "sign in first: run 'aside login'",
        "sign in to aside to use",
    ]
    .iter()
    .any(|w| lower.contains(w))
}

/// A JavaScript string literal (JSON strings are valid ES2019+ literals).
fn js(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_owned())
}

/// The last line the script printed with this call's `mark`.
fn parse_result(text: &str, mark: &str) -> Option<Value> {
    text.lines()
        .rev()
        .find_map(|line| line.trim_start().strip_prefix(mark))
        .and_then(|json| serde_json::from_str(json.trim()).ok())
}

/// read_page's text window: `offset` and `max_chars` count characters. `nextOffset` is always past
/// `offset`: an answer that cannot advance says `zeroProgress` instead, so a paging caller ends.
pub(super) fn read_page_value(value: Value, offset: Option<u32>, max_chars: Option<u32>) -> Value {
    read_page_value_with_pre_redaction_chars(value, offset, max_chars, None)
}

fn read_page_value_with_pre_redaction_chars(
    mut value: Value,
    offset: Option<u32>,
    max_chars: Option<u32>,
    pre_redaction_text_chars: Option<usize>,
) -> Value {
    let text = value
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let js_truncated = value.get("truncated") == Some(&Value::Bool(true));
    let counted = value.get("totalChars").is_some();
    let limit = max_chars
        .map_or(READ_PAGE_DEFAULT_CHARS, |m| m as usize)
        .min(READ_PAGE_MAX_CHARS);
    let (start, total, window, end) = match (
        value.get("totalChars").and_then(Value::as_u64),
        value.get("offset").and_then(Value::as_u64),
    ) {
        (Some(js_total), Some(js_offset)) => {
            let total = js_total as usize;
            let start = (js_offset as usize).min(total);
            let window: String = text.chars().take(limit).collect();
            let returned_chars = pre_redaction_text_chars
                .map(|n| n.min(limit))
                .unwrap_or_else(|| window.chars().count());
            let end = start.saturating_add(returned_chars).min(total);
            (start, total, window, end)
        }
        _ => {
            let total = text.chars().count();
            let start = (offset.unwrap_or(0) as usize).min(total);
            let window: String = text.chars().skip(start).take(limit).collect();
            let end = start + window.chars().count();
            (start, total, window, end)
        }
    };
    let truncated = js_truncated || end < total;
    // Nothing was read before the end of the page, or the page script had no room for text at all.
    let stuck = end <= start && (start < total || (js_truncated && !counted));
    if let Some(obj) = value.as_object_mut() {
        obj.insert("text".into(), Value::String(window));
        obj.insert("format".into(), json!("text"));
        obj.insert("offset".into(), json!(start));
        obj.insert("totalChars".into(), json!(total));
        obj.insert("truncated".into(), json!(truncated));
        if stuck {
            obj.insert("zeroProgress".into(), json!(true));
        }
        if end < total && !stuck {
            obj.insert("nextOffset".into(), json!(end));
        } else {
            obj.remove("nextOffset");
        }
    }
    value
}

/// Whether `policy` keeps agent tabs off `url`: agent access is off, or its host is blocked.
pub(super) fn blocked_by(policy: &ScreenBrowserPolicy, url: &str) -> bool {
    !policy.agent_access || url_is_blocked(url, &policy.blocked_browser_hosts)
}

/// The plain form of a URL an agent tab may load or stay on, or None. It is the host's agent URL
/// rule (`screen::tabs::agent_url`: one plain form, no userinfo, no obfuscated or ambiguous host,
/// tier A origins refused), narrowed to http(s) and `about:blank`, so file:, data:, javascript:,
/// blob:, browser-internal and local preview pages are refused. http(s) answers the parser's form.
pub(super) fn agent_page_url(raw: &str) -> Option<String> {
    if agent_url::problem(raw).is_some() {
        return None;
    }
    let plain = agent_url::normalized(raw);
    if plain.eq_ignore_ascii_case("about:blank") {
        return Some("about:blank".to_owned());
    }
    let parsed = url::Url::parse(&plain)
        .ok()
        .filter(|u| matches!(u.scheme(), "http" | "https") && u.host().is_some())?;
    (!agent_url::is_tier_a(&plain)).then(|| parsed.as_str().to_owned())
}

/// Why a page an engine reports is one no agent tab may stay on: no URL, a URL outside
/// [agent_page_url] (`restricted_url`), or agent access off / a blocked host (`blocked_host`).
pub(super) fn page_refusal(
    policy: &ScreenBrowserPolicy,
    url: Option<&str>,
) -> Option<ScreenTabRefusalReason> {
    let Some(plain) = url.and_then(agent_page_url) else {
        return Some(ScreenTabRefusalReason::RestrictedUrl);
    };
    let raw = url.unwrap_or_default();
    (blocked_by(policy, &plain) || blocked_by(policy, raw))
        .then_some(ScreenTabRefusalReason::BlockedHost)
}

/// Redacts an engine answer's `url`, `title` and `text` in place like every observed page, after
/// bounding url and title.
pub(super) fn redact_page_fields(value: &mut Value) {
    let Some(obj) = value.as_object_mut() else {
        return;
    };
    if let Some(Value::String(url)) = obj.get_mut("url") {
        let bounded: String = url.chars().take(MAX_PAGE_URL_CHARS).collect();
        *url = redact_url(&bounded);
    }
    if let Some(Value::String(title)) = obj.get_mut("title") {
        let bounded: String = title.chars().take(MAX_PAGE_TITLE_CHARS).collect();
        *title = redact_observed_text(&bounded);
    }
    if let Some(Value::String(text)) = obj.get_mut("text") {
        *text = redact_observed_text(text);
    }
}

pub(super) fn ok(tab_ref: Option<ScreenTabRef>, value: Value) -> TabSend {
    let truncated = ScreenRelayValue::new(value.clone()).is_none();
    TabSend::Answered(ScreenTabOutcome::Ok {
        tab_ref,
        value: ScreenRelayValue::new(value),
        truncated,
        receipt: None,
    })
}

pub(super) fn refused(reason: ScreenTabRefusalReason) -> TabSend {
    TabSend::Answered(ScreenTabOutcome::Refused {
        reason,
        receipt: None,
        diagnostic: None,
    })
}

/// A call that did not finish cleanly: an effect may have landed unless nothing was sent.
fn unfinished(ran: Ran, effecting: bool) -> TabSend {
    match ran {
        Ran::Refused(reason) => refused(reason),
        Ran::NotSent => TabSend::NotSent,
        Ran::NoAnswer => TabSend::NoAnswer,
        Ran::Threw if effecting => TabSend::Answered(ScreenTabOutcome::Unknown {
            reason: ScreenTabUnknownReason::LostChannel,
        }),
        Ran::Threw | Ran::Gone | Ran::Value(..) => refused(ScreenTabRefusalReason::Unavailable),
    }
}

#[cfg(test)]
#[path = "aside_tests.rs"]
mod tests;
