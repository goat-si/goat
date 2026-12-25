//! Provider sign-in for ACP registry agents, ported from GOAT v1 (goat-si/goat 916b5ccc1b2):
//! - `packages/provider-acp-registry/src/server/auth.ts`: method discovery on `initialize`
//!   (:135-187), sign-in on a fresh agent process (:234-335: `authenticate` for agent methods,
//!   never for env_var ones, then a session check), URL sign-in as a browser interaction with
//!   consent (:251-276), sign-out (:336-363) and failure details (:32-40).
//! - `packages/provider-core/src/server/providerAuthFlow.ts`: the flow rules (a new flow id per
//!   start, `starting` -> `waiting` -> `verifying` -> `succeeded`/`failed`/`cancelled`, a
//!   five-minute expiry, the user-facing messages, refusals of stale flows and interactions).
//!
//! GOAT 2 differences (lane P2-B fix round, owner wire): an env_var method asks for its variables
//! in a `credentials` interaction (v1 asked the person to set them in provider settings,
//! driverSnapshots.ts:165); the values reach the agent only through its environment and the host
//! stores them as the instance's environment variables, where v1 keeps them. On Unix, `terminal`
//! auth methods run in a pseudo-terminal (`openpty`, modeled on `goat2-engine-claude/src/auth.rs`
//! and v1 `providerLoginTerminal.ts`), surfacing live output and any login URL and then opening a
//! fresh ACP session to verify the persisted credentials. On non-Unix platforms without a login
//! terminal, terminal methods are omitted as v1 does without a PTY (auth.ts:168).
//!
//! GOAT 2 additions (P2-B sign-in fix round, from P2-M's check with real agents): a failed ACP
//! request's detail carries the agent's `error.data` text after its message (Qwen Code answers
//! "Internal error" with the reason in `data.details`), and a sign-in link the agent prints on
//! stderr while `authenticate` runs (Cline's device-code login sends no elicitation) becomes the
//! flow's `authorizationUrl`, with the device code in its message. v1 auth.ts handles neither.

use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_contracts::{
    CredentialOwner, ProviderAuthInteraction, ProviderAuthMethod, ProviderAuthMethodType,
    ProviderAuthPhase, ProviderAuthResponse, ProviderAuthState, ProviderCredentialField,
    ProviderInstanceId,
};
use goat2_engine_api::{EngineError, ProviderTarget};
use serde_json::Value;
use tokio::sync::{mpsc, oneshot};

use crate::engine::{AcpEngineFactory, UrlAuthHandler};
use crate::probe::registry::ProbeAuthMethod;

/// v1 providerAuthFlow.ts:80 `timeoutMs` default.
pub const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(300);
/// v1 auth.ts:182-186: method discovery (v1 30 s). Shorter here so it ends, with v1's message,
/// before the GOAT 2 host's 30 s bound on a provider status check (`providers::PROBE_DEADLINE`)
/// that lists the methods of an idle sign-in.
pub const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(25);
/// v1 auth.ts:355-359: sign-out (v1 60 s). Shorter here so it ends, with v1's message, before the
/// GOAT 2 host's 30 s bound on a driver call a command waits on (`providers::DRIVER_CALL_DEADLINE`),
/// leaving time to forget the sign-in afterwards.
pub const SIGN_OUT_TIMEOUT: Duration = Duration::from_secs(25);

const NOT_ACTIVE: &str = "This sign-in is no longer active in this client.";
const INTERACTION_GONE: &str = "This sign-in interaction is no longer available.";
const RESPONSE_IN_PROGRESS: &str = "A sign-in response is already in progress.";
const ENTER_VALUES: &str = "Enter a value for every field.";
const STARTING: &str = "Starting sign-in.";
const WAITING: &str = "Complete sign-in to continue.";
const VERIFYING: &str = "Checking provider sign-in.";
const SUCCEEDED: &str = "Sign-in complete.";
const CANCELLED: &str = "Sign-in cancelled.";
const EXPIRED: &str = "Sign-in expired. Start again.";
const START_FAILED: &str = "Could not start the selected ACP agent.";
const UNSETTABLE_NAME: &str =
    "This sign-in method asks for an environment variable GOAT 2 cannot set.";
#[cfg(any(unix, windows))]
const TERMINAL_INTERACTION_ID: &str = "terminal";
#[cfg(any(unix, windows))]
const TRANSCRIPT_CHARS: usize = 16_384;

/// What one agent process does right after `initialize`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignInAction {
    /// Read the advertised sign-in methods and stop (v1 `discoverMethods`).
    Discover,
    /// Sign in with this method, then open a session to check it (v1 `authenticate`).
    Authenticate { method_id: String },
    /// Reconnect after a terminal login command exited 0 and open a session to verify persisted
    /// credentials (v1 `auth.ts:290-304`).
    VerifySession,
    /// ACP `logout` (v1 `logout`).
    Logout,
    /// ACP `session/list` for `cwd` from `cursor` (v1 probeManagement.ts:183-260
    /// `listAcpRegistrySessions`), only when the agent advertises `sessionCapabilities.list`.
    ListSessions { cwd: String, cursor: Option<String> },
}

/// What a run that stops after `initialize` found.
#[derive(Debug, Clone, PartialEq)]
pub enum SignInOutcome {
    /// The raw `initialize` result.
    Discovered(Value),
    SignedOut,
    /// The agent does not advertise ACP `logout` (v1 AcpSessionRuntime.ts:1970-1979): nothing
    /// was asked of it.
    LogoutUnsupported,
    /// The agent's `session/list` answer and the raw `initialize` result it was given under.
    SessionsListed {
        initialize: Value,
        page: Value,
    },
    /// The agent does not advertise `sessionCapabilities.list`: nothing was asked of it.
    SessionListUnsupported,
}

/// One sign-in step on an agent process, handed to the engine with
/// [AcpEngineFactory::with_sign_in]. The engine records a v1 failure detail or an outcome here.
pub struct SignInRun {
    action: SignInAction,
    on_verifying: Box<dyn Fn() + Send + Sync>,
    on_link: Box<LinkHandler>,
    link: Mutex<LinkWatch>,
    /// Values to keep out of this run's failures and sign-in links (see [Secrets]).
    secrets: Mutex<Secrets>,
    /// The command that actually advertised these methods, for a subsequent single-use login.
    pub(crate) program: std::sync::OnceLock<std::path::PathBuf>,
    pub(crate) credential_names: std::sync::OnceLock<Vec<String>>,
    result: Mutex<Option<Result<SignInOutcome, String>>>,
}

/// Values the agent could echo back. `plausible`: the instance's variables and inherited
/// values that look secret, replaced from [MIN_REDACTED_CHARS] characters on. `given`: values
/// the person typed into secret fields, replaced whatever their length.
#[derive(Default, Clone)]
pub(crate) struct Secrets {
    plausible: Vec<String>,
    given: Vec<String>,
    /// User names and passwords of the URLs among `plausible` and `given`.
    user_info: Vec<String>,
}

impl Secrets {
    /// The values to replace, longest first, each once. A value that is a URL with user info
    /// also gives its password and user name (as written and percent-decoded) as plausible
    /// values: an agent may print the credential without the rest of the URL.
    fn values(&self) -> Vec<&str> {
        let mut values: Vec<&str> = self
            .plausible
            .iter()
            .chain(&self.user_info)
            .filter(|s| s.chars().count() >= MIN_REDACTED_CHARS)
            .chain(self.given.iter().filter(|s| !s.is_empty()))
            .map(String::as_str)
            .collect();
        values.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        values.dedup();
        values
    }

    /// Add plausible values, with the user info of the ones that are URLs.
    fn add_plausible(&mut self, values: impl IntoIterator<Item = String>) {
        for value in values {
            self.add_user_info(&value);
            self.plausible.push(value);
        }
    }

    /// Add values the person gave, with the user info of the ones that are URLs.
    fn add_given(&mut self, values: impl IntoIterator<Item = String>) {
        for value in values {
            self.add_user_info(&value);
            self.given.push(value);
        }
    }

    fn add_user_info(&mut self, value: &str) {
        if let Ok(url) = reqwest::Url::parse(value) {
            let parts = [Some(url.username()), url.password()];
            for part in parts.into_iter().flatten().filter(|p| !p.is_empty()) {
                self.user_info.push(part.to_owned());
                self.user_info.push(percent_decode(part));
            }
        }
    }

    /// True when `text`, as it is or percent-decoded, holds one of the values.
    fn found_in(&self, text: &str) -> bool {
        let decoded = percent_decode(text);
        self.values()
            .iter()
            .any(|v| text.contains(v) || decoded.contains(v))
    }
}

/// Gets a sign-in link and the device code seen with it (see [SignInRun::on_link]).
type LinkHandler = dyn Fn(&str, Option<&str>) + Send + Sync;

/// What the stderr watch of one sign-in run has seen (see [SignInRun::stderr_line]).
#[derive(Default)]
struct LinkWatch {
    /// True only while `authenticate` runs.
    authenticating: bool,
    url: Option<String>,
    code: Option<String>,
}

impl SignInRun {
    pub fn new(action: SignInAction) -> Self {
        Self {
            action,
            on_verifying: Box::new(|| {}),
            on_link: Box::new(|_, _| {}),
            link: Mutex::new(LinkWatch::default()),
            secrets: Mutex::new(Secrets::default()),
            program: std::sync::OnceLock::new(),
            credential_names: std::sync::OnceLock::new(),
            result: Mutex::new(None),
        }
    }

    /// Called once sign-in is done and the session check starts (v1 `context.verifying`).
    pub fn on_verifying(mut self, f: impl Fn() + Send + Sync + 'static) -> Self {
        self.on_verifying = Box::new(f);
        self
    }

    /// Called with the first sign-in link (and the device code, once seen) the agent prints on
    /// stderr while `authenticate` runs (GOAT 2 addition, see [SignInRun::stderr_line]).
    pub fn on_link(mut self, f: impl Fn(&str, Option<&str>) + Send + Sync + 'static) -> Self {
        self.on_link = Box::new(f);
        self
    }

    pub fn action(&self) -> &SignInAction {
        &self.action
    }

    /// v1's detail for an `initialize` that failed in this run.
    pub(crate) fn initialize_failure(&self) -> &'static str {
        match self.action {
            SignInAction::Discover => "Could not discover this agent's sign-in methods.",
            SignInAction::Authenticate { .. } => "Could not initialize the selected ACP agent.",
            SignInAction::VerifySession => {
                "The provider could not create a session after terminal sign-in."
            }
            SignInAction::Logout => {
                "This ACP agent could not sign out. It may not advertise logout support."
            }
            SignInAction::ListSessions { .. } => "Could not list the ACP agent's sessions.",
        }
    }

    /// v1's detail for a post-sign-in `session/new` verification that failed.
    pub(crate) fn verify_failure(&self) -> &'static str {
        match self.action {
            SignInAction::VerifySession => {
                "The provider could not create a session after terminal sign-in."
            }
            _ => "The provider could not create a session after sign-in.",
        }
    }

    pub(crate) fn verifying(&self) {
        (self.on_verifying)();
    }

    /// Start or stop watching stderr for a sign-in link. Stopping waits for a link being
    /// reported, so nothing is reported once it returns (the session check comes after).
    pub(crate) fn authenticating(&self, on: bool) {
        self.link
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .authenticating = on;
    }

    /// One stderr line of the agent (GOAT 2 addition, P2-B sign-in fix round). While
    /// `authenticate` runs, the first https link that is a usable sign-in URL is reported, and
    /// again once a device code line (`Enter this code in your browser: HFDJ-KZGB`) is seen. The
    /// line itself is never logged here.
    pub(crate) fn stderr_line(&self, line: &str) {
        let mut watch = self.link.lock().unwrap_or_else(|e| e.into_inner());
        if !watch.authenticating {
            return;
        }
        if watch.code.is_none()
            && let Some(code) = device_code(line)
        {
            watch.code = Some(code);
            if let Some(url) = &watch.url {
                (self.on_link)(url, watch.code.as_deref());
            }
            return;
        }
        if watch.url.is_none()
            && let Some(url) = stderr_sign_in_url(line)
            && sign_in_prompt(line)
            && !self
                .secrets
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .found_in(&url)
        {
            (self.on_link)(&url, watch.code.as_deref());
            watch.url = Some(url);
        }
    }

    /// Values the agent may echo (the instance's variables): replaced in every failure of this
    /// run from [MIN_REDACTED_CHARS] characters on, and never part of a published sign-in link.
    fn keep_secrets(&self, values: impl IntoIterator<Item = String>) {
        self.secrets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .add_plausible(values);
    }

    /// Values the person typed into secret fields: replaced whatever their length.
    fn keep_given(&self, values: impl IntoIterator<Item = String>) {
        self.secrets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .add_given(values);
    }

    /// The environment the agent process gets (inherited and set): values whose names look
    /// secret, and URLs with user info, are kept like the instance's variables
    /// ([inherited_secrets]).
    pub(crate) fn keep_launch_secrets(&self, vars: impl IntoIterator<Item = (String, String)>) {
        self.keep_secrets(inherited_secrets(vars));
    }

    /// A failed ACP request of this run: v1's detail, then the agent's text ([error_text]) with
    /// the run's secrets replaced before v1's 500-character cut, so no part of one survives it.
    pub(crate) fn agent_failure(
        &self,
        detail: &str,
        message: &str,
        data: Option<&Value>,
    ) -> EngineError {
        let text = self.redacted(error_text(message, data));
        self.fail(failure_detail(detail, Some(&text)))
    }

    fn redacted(&self, text: String) -> String {
        redact(
            text,
            &self.secrets.lock().unwrap_or_else(|e| e.into_inner()),
        )
    }

    /// Record a failure (the first one wins, secrets replaced) and end the start with it.
    pub(crate) fn fail(&self, detail: String) -> EngineError {
        let detail = self.redacted(detail);
        let mut result = self.result.lock().unwrap_or_else(|e| e.into_inner());
        if result.is_none() {
            *result = Some(Err(detail.clone()));
        }
        EngineError::StartFailed(detail)
    }

    /// Record what the run found and end the start (nothing else runs on this process).
    pub(crate) fn finish(&self, outcome: SignInOutcome) -> EngineError {
        *self.result.lock().unwrap_or_else(|e| e.into_inner()) = Some(Ok(outcome));
        EngineError::StartFailed("sign-in step finished".into())
    }

    fn take(&self) -> Option<Result<SignInOutcome, String>> {
        self.result.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    /// Called only on a silent transport exit before the first initialize response.
    pub(crate) fn discard_initialize_failure(&self) {
        self.take();
    }
}

/// The first https URL on a stderr line, when it is a usable sign-in URL (v1
/// `normalizeAcpRegistryWebUrl`, [crate::probe::registry::normalize_web_url], with a host);
/// plain http and malformed links are ignored.
pub(crate) fn stderr_sign_in_url(line: &str) -> Option<String> {
    let start = line.find("https://")?;
    let raw = line[start..]
        .split(|c: char| c.is_whitespace() || c.is_control() || "\"'<>`".contains(c))
        .next()?
        .trim_end_matches(|c: char| ".,;:)]}!".contains(c));
    let url = crate::probe::registry::normalize_web_url(raw)?;
    let parsed = reqwest::Url::parse(&url).ok()?;
    // A link with user info carries a credential, never a sign-in page (fix round 3).
    (parsed.scheme() == "https"
        && parsed.host_str().is_some_and(|h| !h.is_empty())
        && parsed.username().is_empty()
        && parsed.password().is_none())
    .then_some(url)
}

/// Words that make a stderr line read as a sign-in prompt (Cline prints `[acp/auth] <link>`).
const SIGN_IN_WORDS: &[&str] = &[
    "[acp/auth]",
    "login",
    "log in",
    "sign in",
    "sign-in",
    "signin",
    "device",
    "user_code",
    "verification",
    "authorize",
    "authenticate",
];

/// True when the line, links left out, reads as a sign-in prompt: a link an agent prints for
/// another reason ("using base url https://...") is not a sign-in page.
pub(crate) fn sign_in_prompt(line: &str) -> bool {
    let words = line
        .split_whitespace()
        .filter(|w| !w.contains("://"))
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    SIGN_IN_WORDS.iter().any(|w| words.contains(w))
}

/// Names whose values are kept as secrets when the agent inherits them.
const SECRET_NAME_PARTS: &[&str] = &["KEY", "TOKEN", "SECRET", "PASSWORD", "CREDENTIAL"];

/// The values of an agent's environment that look secret: a name containing KEY, TOKEN,
/// SECRET, PASSWORD or CREDENTIAL (any case), or a URL with user info.
pub(crate) fn inherited_secrets(vars: impl IntoIterator<Item = (String, String)>) -> Vec<String> {
    vars.into_iter()
        .filter(|(name, value)| {
            let upper = name.to_ascii_uppercase();
            SECRET_NAME_PARTS.iter().any(|p| upper.contains(p))
                || reqwest::Url::parse(value)
                    .is_ok_and(|u| !u.username().is_empty() || u.password().is_some())
        })
        .map(|(_, value)| value)
        .collect()
}

/// Percent-decoding of `text` (`%XX` sequences; anything else kept), lossy for non-UTF-8.
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2]))
        {
            out.push((h * 16 + l) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Percent-encoding of `value`, every byte outside `keep` and ASCII letters and digits as
/// `%XX` (upper- or lower-case hex).
fn percent_encode(value: &str, keep: &str, upper: bool) -> String {
    let mut out = String::with_capacity(value.len());
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || keep.as_bytes().contains(&b) {
            out.push(b as char);
        } else if upper {
            out.push_str(&format!("%{b:02X}"));
        } else {
            out.push_str(&format!("%{b:02x}"));
        }
    }
    out
}

/// The forms an agent may echo a value in: as it is, percent-encoded (RFC 3986 unreserved
/// kept, and JavaScript `encodeURIComponent`'s set, upper- and lower-case hex) and
/// JSON-escaped.
fn echo_forms(value: &str) -> Vec<String> {
    let mut forms = vec![value.to_owned()];
    for keep in ["-._~", "-_.!~*'()"] {
        for upper in [true, false] {
            forms.push(percent_encode(value, keep, upper));
        }
    }
    if let Ok(json) = serde_json::to_string(value) {
        forms.push(json[1..json.len() - 1].to_owned());
    }
    forms.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    forms.dedup();
    forms
}

/// A device code on a stderr line without a link, as Cline prints it (`Enter this code in your
/// browser: HFDJ-KZGB`): the word after the last colon of a line that asks to enter a code
/// ("enter" before "code"), made of upper-case letters and digits in groups joined by `-`, 4 to
/// 32 characters. Error codes (`error code: E-500`) are not prompts.
pub(crate) fn device_code(line: &str) -> Option<String> {
    let lower = line.to_ascii_lowercase();
    let prompt = lower
        .find("enter")
        .is_some_and(|at| lower[at..].contains("code"));
    if line.contains("://") || !prompt {
        return None;
    }
    let (_, rest) = line.rsplit_once(':')?;
    let token = rest
        .split_whitespace()
        .next()?
        .trim_end_matches(|c: char| ".,;!".contains(c));
    let groups: Vec<&str> = token.split('-').collect();
    let ok = (4..=32).contains(&token.len())
        && groups.len() >= 2
        && groups.iter().all(|g| {
            !g.is_empty()
                && g.chars()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        });
    ok.then(|| token.to_owned())
}

/// A failed ACP request as text for [failure_detail]: its message, then the agent's own detail
/// from `error.data` (`details`, else `message`, else `data` itself when it is a string)
/// when it adds something (GOAT 2 addition: v1 used the message only, so Qwen Code's "Internal
/// error" hid its reason).
pub fn error_text(message: &str, data: Option<&Value>) -> String {
    let message = message.trim();
    let detail = data.and_then(|data| {
        data.get("details")
            .and_then(Value::as_str)
            .or_else(|| data.get("message").and_then(Value::as_str))
            .or_else(|| data.as_str())
    });
    match detail
        .map(str::trim)
        .filter(|d| !d.is_empty() && !message.contains(d))
    {
        None => message.to_owned(),
        Some(detail) if message.is_empty() => detail.to_owned(),
        Some(detail) => {
            let sep = if message.ends_with(['.', ':']) {
                " "
            } else {
                ": "
            };
            format!("{message}{sep}{detail}")
        }
    }
}

/// v1 `formatFailureDetail` (auth.ts:32-40): the agent's own error message after the detail,
/// trimmed and cut at 500 characters.
pub fn failure_detail(detail: &str, message: Option<&str>) -> String {
    let Some(message) = message.map(str::trim).filter(|m| !m.is_empty()) else {
        return detail.to_owned();
    };
    let message = if message.chars().count() > 500 {
        format!(
            "{}…",
            message.chars().take(500).collect::<String>().trim_end()
        )
    } else {
        message.to_owned()
    };
    let base = detail.trim_end();
    let sep = if base.ends_with('.') { " " } else { ". " };
    format!("{base}{sep}{message}")
}

/// v1 auth.ts:166-176: the advertised methods as sign-in methods: ids of at most 128
/// characters, terminal methods included on Unix and Windows (a Unix pseudo-terminal or a Windows
/// pseudo console runs the login command) and omitted elsewhere, at most 32, env_var as
/// credentials.
pub fn provider_auth_methods(methods: &[ProbeAuthMethod]) -> Vec<ProviderAuthMethod> {
    methods
        .iter()
        .filter(|m| {
            m.id.chars().count() <= 128 && (cfg!(any(unix, windows)) || m.kind != "terminal")
        })
        .take(32)
        .map(|m| ProviderAuthMethod {
            id: m.id.clone(),
            account_email: None,
            can_remove: None,
            name: m.name.clone(),
            description: m.description.clone(),
            r#type: match m.kind.as_str() {
                "env_var" => ProviderAuthMethodType::Credentials,
                "terminal" => ProviderAuthMethodType::Terminal,
                _ => ProviderAuthMethodType::Agent,
            },
        })
        .collect()
}

/// Run `run` on a fresh agent process started the way a session starts (v1 auth.ts
/// `makeRuntime`: the catalog's runtime spawn) for `target`, with `extra_env` added to its
/// environment only (never its arguments). `Ok(None)`: a sign-in whose session check passed.
pub async fn run_on_agent(
    factory: &AcpEngineFactory,
    target: &ProviderTarget,
    cwd: &Path,
    extra_env: &BTreeMap<String, String>,
    run: Arc<SignInRun>,
    url_auth: Option<UrlAuthHandler>,
) -> Result<Option<SignInOutcome>, String> {
    let mut target = target.clone();
    // The instance's variables (kept like plausible secrets) and the values the person gave in
    // this flow (`extra_env`, replaced whatever their length) stay out of this run's failures
    // and sign-in links: discovery, sign-in and sign-out alike. The engine adds the inherited
    // values that look secret once it knows the agent's launch.
    run.keep_secrets(
        target
            .launch
            .iter()
            .flat_map(|launch| launch.env.values().cloned()),
    );
    run.keep_given(extra_env.values().cloned());
    if !extra_env.is_empty() {
        let _ = run
            .credential_names
            .set(extra_env.keys().cloned().collect());
        let launch = target.launch.get_or_insert_with(Default::default);
        launch
            .env
            .extend(extra_env.iter().map(|(k, v)| (k.clone(), v.clone())));
    }
    let mut factory = factory
        .for_target(Some(&target))
        .map_err(|_| START_FAILED.to_owned())?
        .into_owned()
        .for_probe()
        .with_sign_in(Arc::clone(&run));
    if let Some(handler) = url_auth {
        factory = factory.with_url_auth(handler);
    }
    let mut spec = crate::probe::probe_spec(cwd, None);
    spec.engine.provider_instance_id = target.instance_id.clone();
    spec.instance = Some(target);
    let opened = match factory.start_inner(spec).await {
        Ok(started) => {
            crate::probe::AcpProbeSession {
                session: started.session,
                events: started.events,
            }
            .close()
            .await;
            true
        }
        Err(_) => false,
    };
    match run.take() {
        Some(Ok(outcome)) => Ok(Some(outcome)),
        Some(Err(detail)) => Err(detail),
        None if opened => Ok(None),
        None => Err(START_FAILED.to_owned()),
    }
}

/// v1 auth.ts:135-180: the agent's sign-in methods from `initialize` on a fresh process.
pub async fn discover_methods(
    factory: &AcpEngineFactory,
    target: &ProviderTarget,
    cwd: &Path,
) -> Result<Vec<ProbeAuthMethod>, String> {
    discover_program(factory, target, cwd)
        .await
        .map(|(methods, _)| methods)
}

async fn discover_program(
    factory: &AcpEngineFactory,
    target: &ProviderTarget,
    cwd: &Path,
) -> Result<(Vec<ProbeAuthMethod>, std::path::PathBuf), String> {
    let run = Arc::new(SignInRun::new(SignInAction::Discover));
    let found = tokio::time::timeout(
        DISCOVERY_TIMEOUT,
        run_on_agent(
            factory,
            target,
            cwd,
            &BTreeMap::new(),
            Arc::clone(&run),
            None,
        ),
    )
    .await
    .map_err(|_| "The ACP agent did not advertise sign-in methods in time.".to_owned())??;
    match found {
        Some(SignInOutcome::Discovered(raw)) => Ok((
            crate::probe::registry::normalize_auth_methods(Some(&raw), None),
            run.program
                .get()
                .cloned()
                .ok_or_else(|| START_FAILED.to_owned())?,
        )),
        _ => Err("Could not discover this agent's sign-in methods.".to_owned()),
    }
}

/// v1 auth.ts:336-360: ACP `logout` on a fresh process. `Ok(false)`: the agent does not
/// advertise it (the caller still forgets what GOAT kept for the sign-in).
pub async fn sign_out(
    factory: &AcpEngineFactory,
    target: &ProviderTarget,
    cwd: &Path,
) -> Result<bool, String> {
    let run = Arc::new(SignInRun::new(SignInAction::Logout));
    let outcome = tokio::time::timeout(
        SIGN_OUT_TIMEOUT,
        run_on_agent(factory, target, cwd, &BTreeMap::new(), run, None),
    )
    .await
    .map_err(|_| "The ACP agent did not finish signing out in time.".to_owned())??;
    Ok(!matches!(outcome, Some(SignInOutcome::LogoutUnsupported)))
}

/// Names a credentials step may ask for: well formed (the wire's environment variable name,
/// at most 128 characters), never a name the host sets itself (`PATH`, `CODEX_HOME`,
/// `CLAUDE_CONFIG_DIR`, `GOAT2_*`: goat2-host providers/settings.rs `reserved`) and never GOAT's
/// own identity ([crate::probe::support::is_host_identity]). An agent's answer for any other
/// name could never be kept, so such a step is never shown.
pub fn settable_credential_name(name: &str) -> bool {
    let mut chars = name.chars();
    let well_formed = name.len() <= 128
        && chars
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
    well_formed
        && !name.starts_with("GOAT2_")
        && !name.starts_with("GOAT_")
        && !name.eq_ignore_ascii_case("PATH")
        && !matches!(name, "CODEX_HOME" | "CLAUDE_CONFIG_DIR")
        && !crate::probe::support::is_host_identity(name)
}

/// The credentials step's fields: the agent's names once each, in its order; Err (a fixed
/// message) when one of them cannot be set.
pub fn credential_names(names: &[String]) -> Result<Vec<String>, String> {
    let mut fields: Vec<String> = Vec::new();
    for name in names {
        if !settable_credential_name(name) {
            return Err(UNSETTABLE_NAME.to_owned());
        }
        if !fields.contains(name) {
            fields.push(name.clone());
        }
    }
    Ok(fields)
}

/// v1 auth.ts:234-330 for one method. An env_var method first asks the person for its variables
/// (a `credentials` interaction) and checks them on the agent without `authenticate`; the
/// values come back for the caller to store. A terminal method runs the login command inside a
/// Unix PTY, surfaces terminal output and any login URL, and then opens a fresh ACP session to
/// verify persisted credentials. An agent method runs `authenticate`, a URL sign-in the agent
/// asks for meanwhile becomes a browser interaction. Either way a session must open.
pub async fn sign_in(
    factory: &AcpEngineFactory,
    target: &ProviderTarget,
    cwd: &Path,
    method: &ProbeAuthMethod,
    flow: &FlowHandle,
) -> Result<BTreeMap<String, String>, String> {
    if method.kind == "terminal" {
        #[cfg(any(unix, windows))]
        {
            run_terminal_sign_in(factory, target, cwd, method, flow).await?;
            return Ok(BTreeMap::new());
        }
        #[cfg(not(any(unix, windows)))]
        {
            return Err(
                "Interactive provider login is unavailable on this environment.".to_owned(),
            );
        }
    }
    let mut values = BTreeMap::new();
    let mut url_auth = None;
    if method.kind == "env_var" {
        let names = credential_names(&method.env_var_names)?;
        if !names.is_empty() {
            values = flow.ask_credentials(&names).await?;
        }
    } else {
        url_auth = Some(flow.url_auth());
    }
    let verifying = flow.clone();
    let linked = flow.clone();
    let run = Arc::new(
        SignInRun::new(SignInAction::Authenticate {
            method_id: method.id.clone(),
        })
        .on_verifying(move || verifying.verifying())
        .on_link(move |url, code| linked.sign_in_link(url, code)),
    );
    run_on_agent(factory, target, cwd, &values, run, url_auth).await?;
    Ok(values)
}

/// v1 `runTerminal` + post-login verification (`auth.ts:204-232, 287-304`,
/// `providerLoginTerminal.ts:8-95`): confirm the method on a fresh `initialize` (then close that
/// ACP process), run the agent's command + `method.args` + `method.env` inside a Unix PTY, stream
/// output and surface any login URL, retain terminal output if the login command exits non-zero,
/// and reconnect on exit 0 to verify a session opens with the persisted credentials.
#[cfg(any(unix, windows))]
async fn run_terminal_sign_in(
    factory: &AcpEngineFactory,
    target: &ProviderTarget,
    cwd: &Path,
    method: &ProbeAuthMethod,
    flow: &FlowHandle,
) -> Result<(), String> {
    // Re-check advertised methods on a fresh initialize and close that ACP process before running
    // the terminal login command so it holds no locks (v1 auth.ts:277-289).
    let (fresh_methods, program) = discover_program(factory, target, cwd).await?;
    let mut pinned = target.clone();
    pinned.launch.get_or_insert_with(Default::default).binary = Some(program.clone());
    let target = &pinned;
    let fresh = fresh_methods
        .into_iter()
        .find(|m| m.id == method.id && m.kind == "terminal")
        .ok_or_else(|| "The agent no longer advertises this sign-in method.".to_owned())?;
    let inst_factory =
        crate::probe::instance_factory(factory, target).map_err(|_| START_FAILED.to_owned())?;
    let command = crate::probe::effective_command(&inst_factory, inst_factory.probe_config(), cwd)
        .map_err(|_| START_FAILED.to_owned())?;
    let mut launch = crate::process::Launch::new(program).without_host_identity();
    launch.args = command
        .args
        .iter()
        .chain(fresh.terminal_args.iter())
        .map(Into::into)
        .collect();
    launch.cwd = Some(cwd.to_path_buf());
    launch.remove_env(command.env_remove.iter().cloned());
    launch.env_set = command
        .env
        .iter()
        .map(|(k, v)| (k.into(), v.into()))
        .collect();
    for (k, v) in &fresh.terminal_env {
        launch.env_set.retain(|(name, _)| name != k.as_str());
        launch.env_set.push((k.into(), v.into()));
    }
    let child_env = launch.child_environment();
    let mut secrets = Secrets::default();
    secrets.add_plausible(
        target
            .launch
            .iter()
            .flat_map(|l| l.env.values().cloned())
            .chain(inherited_secrets(child_env.clone())),
    );
    let secrets = Arc::new(secrets);

    struct KillTerminalOnDrop(Option<Arc<pty::Terminal>>);
    impl Drop for KillTerminalOnDrop {
        fn drop(&mut self) {
            if let Some(terminal) = self.0.take() {
                terminal.kill();
            }
        }
    }
    let terminal = Arc::new(
        pty::Terminal::spawn(&launch)
            .map_err(|_| "Could not open the provider sign-in terminal.".to_owned())?,
    );
    let mut terminal_guard = KillTerminalOnDrop(Some(Arc::clone(&terminal)));
    if !flow.set_terminal_waiting(Arc::clone(&terminal)) {
        return Err(NOT_ACTIVE.to_owned());
    }

    let reader = terminal.reader();
    let output_flow = flow.clone();
    let output_terminal = Arc::clone(&terminal);
    let url_secrets = Arc::clone(&secrets);
    let (output_done, output_closed) = oneshot::channel::<(String, u64)>();
    std::thread::spawn(move || {
        let mut transcript = String::new();
        let mut offset: u64 = 0;
        let mut pending: Vec<u8> = Vec::new();
        let mut line_buf = String::new();
        let mut seen_url: Option<String> = None;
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
            offset += append_terminal_output(&mut transcript, &chunk);
            // Once the person typed, an echoed paste (a callback URL with its code) is never taken
            // for the sign-in link.
            if seen_url.is_none() && output_terminal.nothing_typed() {
                line_buf.push_str(&chunk);
                while let Some(pos) = line_buf.find(['\n', '\r']) {
                    let line = line_buf[..pos].to_owned();
                    line_buf.drain(..=pos);
                    if let Some(url) = pty_sign_in_url(&line, &url_secrets) {
                        seen_url = Some(url);
                        break;
                    }
                }
                if seen_url.is_none() && line_buf.len() > 4096 {
                    let keep = line_buf.len() - 2048;
                    let cut = line_buf.ceil_char_boundary(keep);
                    line_buf.drain(..cut);
                }
            }
            output_flow.update_terminal_output(
                output_terminal.masked(&transcript, offset),
                offset,
                seen_url.clone(),
            );
        }
        if seen_url.is_none()
            && output_terminal.nothing_typed()
            && !line_buf.is_empty()
            && let Some(url) = pty_sign_in_url(&line_buf, &url_secrets)
        {
            seen_url = Some(url);
            output_flow.update_terminal_output(
                output_terminal.masked(&transcript, offset),
                offset,
                seen_url,
            );
        }
        let _ = output_done.send((output_terminal.masked(&transcript, offset), offset));
    });

    let code = loop {
        if let Some(code) = terminal.try_wait() {
            break code;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    };
    terminal_guard.0 = None;
    let final_output = tokio::time::timeout(Duration::from_secs(5), output_closed)
        .await
        .ok()
        .and_then(Result::ok);
    flow.clear_terminal_waiting();

    if code != Some(0) {
        if let Some((output, offset)) = final_output {
            flow.retain_terminal_output(output, offset);
        } else {
            flow.retain_current_terminal_output();
        }
        return Err("The provider login command did not finish successfully.".to_owned());
    }

    flow.verifying();
    let verifying = flow.clone();
    let run = Arc::new(
        SignInRun::new(SignInAction::VerifySession).on_verifying(move || verifying.verifying()),
    );
    run_on_agent(factory, target, cwd, &BTreeMap::new(), run, None).await?;
    Ok(())
}

/// Extract a usable https login URL from one terminal output line, never leaking secrets.
#[cfg(any(unix, windows))]
fn pty_sign_in_url(raw_line: &str, secrets: &Secrets) -> Option<String> {
    let line = goat2_engine_api::terminal_text::strip_ansi(raw_line);
    let url = stderr_sign_in_url(&line)?;
    (!secrets.found_in(&url)).then_some(url)
}

/// Append terminal output and keep the last [TRANSCRIPT_CHARS] UTF-16 code units (matching v1
/// `providerLoginTerminal.ts` and `goat2-engine-claude/src/auth.rs`).
#[cfg(any(unix, windows))]
fn append_terminal_output(transcript: &mut String, chunk: &str) -> u64 {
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
        terminal: Arc<pty::Terminal>,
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
                flow.state = ProviderAuthState {
                    phase: ProviderAuthPhase::Verifying,
                    authorization_url: None,
                    message: Some(VERIFYING.into()),
                    interaction: Some(None),
                    ..flow.state.clone()
                };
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
            flow.state = ProviderAuthState {
                phase: ProviderAuthPhase::Verifying,
                authorization_url: None,
                message: Some(VERIFYING.into()),
                interaction: Some(None),
                ..flow.state.clone()
            };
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
        let flow = {
            let mut flows = self.lock();
            if flows.get(instance_id).is_none_or(|f| f.id != flow_id) {
                return Err(EngineError::Unavailable(NOT_ACTIVE.into()));
            }
            flows.remove(instance_id).expect("checked")
        };
        if let Some(task) = flow.task {
            task.abort();
        }
        #[cfg(any(unix, windows))]
        if let Some(Waiting::Terminal { terminal, .. }) = flow.waiting {
            terminal.kill();
        }
        let state = cancelled(&flow.state);
        let _ = flow.updates.send(state.clone());
        Ok(state)
    }

    /// End the instance's running flow, cancelled (v1 logout, providerAuthFlow.ts:488-505).
    pub fn end(&self, instance_id: &str) {
        let flow = self.lock().remove(instance_id);
        if let Some(flow) = flow {
            if let Some(task) = flow.task {
                task.abort();
            }
            #[cfg(any(unix, windows))]
            if let Some(Waiting::Terminal { terminal, .. }) = flow.waiting {
                terminal.kill();
            }
            let _ = flow.updates.send(cancelled(&flow.state));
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

/// Shorter instance or inherited values are not replaced: they are not plausibly secret, and
/// replacing `openai` or `1` would blank ordinary words of a message. Values the person typed
/// into secret fields are replaced whatever their length.
pub const MIN_REDACTED_CHARS: usize = 8;

/// `text` with every secret ([Secrets::values]) replaced in each of its [echo_forms], the longest
/// values first, so a value inside another leaves no fragment of the longer one.
fn redact(mut text: String, secrets: &Secrets) -> String {
    for value in secrets.values() {
        for form in echo_forms(value) {
            text = text.replace(form.as_str(), "<redacted>");
        }
    }
    text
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
            flow.state = ProviderAuthState {
                phase: ProviderAuthPhase::Verifying,
                authorization_url: None,
                message: Some(VERIFYING.into()),
                interaction: Some(None),
                ..flow.state.clone()
            };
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
        let (tx, rx) = oneshot::channel();
        let field_names: Vec<String> = fields.iter().map(|f| f.name.clone()).collect();
        let interaction_id = id.to_owned();
        let shown = self.publish(|flow| {
            flow.waiting = Some(Waiting::Credentials {
                id: interaction_id.clone(),
                fields: field_names,
                answer: tx,
            });
            flow.state = ProviderAuthState {
                phase: ProviderAuthPhase::Waiting,
                authorization_url: None,
                message: Some(WAITING.into()),
                interaction: Some(Some(ProviderAuthInteraction::Credentials {
                    id: interaction_id,
                    fields,
                })),
                ..flow.state.clone()
            };
        });
        if !shown {
            return Err(NOT_ACTIVE.to_owned());
        }
        rx.await.map_err(|_| NOT_ACTIVE.to_owned())
    }

    /// Enter `waiting` with a live Unix PTY terminal interaction (`providerLoginTerminal.ts`).
    #[cfg(any(unix, windows))]
    fn set_terminal_waiting(&self, terminal: Arc<pty::Terminal>) -> bool {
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
    fn update_terminal_output(&self, output: String, offset: u64, auth_url: Option<String>) {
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
    fn clear_terminal_waiting(&self) {
        let mut flows = self.flows.lock();
        if let Some(flow) = flows
            .get_mut(&self.instance_id)
            .filter(|f| f.id == self.flow_id)
        {
            flow.waiting = None;
        }
    }

    #[cfg(any(unix, windows))]
    fn retain_terminal_output(&self, output: String, offset: u64) {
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
    fn retain_current_terminal_output(&self) {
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
        let (tx, rx) = oneshot::channel();
        let id = self.flow_id.clone();
        let shown = self.publish(|flow| {
            flow.waiting = Some(Waiting::Credentials {
                id: id.clone(),
                fields: vec![name.to_owned()],
                answer: tx,
            });
            flow.state = ProviderAuthState {
                phase: ProviderAuthPhase::Waiting,
                authorization_url: Some(url.to_owned()),
                message: Some(message.to_owned()),
                interaction: Some(Some(ProviderAuthInteraction::Credentials {
                    id: id.clone(),
                    fields: vec![ProviderCredentialField {
                        name: name.to_owned(),
                        label: label.to_owned(),
                        secret: false,
                    }],
                })),
                ..flow.state.clone()
            };
        });
        if !shown {
            return Err(NOT_ACTIVE.to_owned());
        }
        let mut values = rx.await.map_err(|_| NOT_ACTIVE.to_owned())?;
        Ok(values.remove(name).unwrap_or_default())
    }

    /// `verifying` with this message (v1 Antigravity "Waiting for Google to finish sign-in.").
    pub fn verifying_with(&self, message: &str) {
        self.publish(|flow| {
            flow.waiting = None;
            flow.state = ProviderAuthState {
                phase: ProviderAuthPhase::Verifying,
                authorization_url: None,
                message: Some(message.to_owned()),
                interaction: Some(None),
                ..flow.state.clone()
            };
        });
    }

    /// The flow's last state: succeeded, or failed with the detail (secrets replaced). The flow
    /// is removed, so its sender drops (v1 providerAuthFlow.ts:360-391).
    fn finish(&self, result: Result<(), String>) {
        let mut flow = {
            let mut flows = self.flows.lock();
            if flows
                .get(&self.instance_id)
                .is_none_or(|f| f.id != self.flow_id)
            {
                return;
            }
            flows.remove(&self.instance_id).expect("checked")
        };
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

/// What the person typed into a sign-in terminal, masked wherever it shows up in the terminal's
/// output ([goat2_engine_api::terminal_text::TypedInput]): the Windows console echoes a line a
/// command reads in cooked mode, and a command may print a pasted value itself.
#[cfg(any(unix, windows))]
#[derive(Default)]
struct Typed(Mutex<goat2_engine_api::terminal_text::TypedInput>);

#[cfg(any(unix, windows))]
impl Typed {
    fn remember(&self, data: &str, at: u64) {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(data, at);
    }

    fn mask(&self, transcript: &str, end: u64) -> String {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .mask(transcript, end)
    }

    fn is_empty(&self) -> bool {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).is_empty()
    }
}

#[cfg(windows)]
mod pty {
    //! The Windows pseudo console ([goat2_engine_api::conpty]) running one ACP login command in
    //! its own job. The program resolves as the driver's other spawns resolve it (an npm shim to its
    //! native `.exe` or `node.exe` with its script, never `cmd.exe`); a program that is still a
    //! `.cmd`/`.bat` file is refused, so no shell reads the agent's arguments. The environment is
    //! the one the Unix spawn's `Command` would give the child.

    use std::ffi::OsString;

    use goat2_engine_api::conpty;

    use crate::process::{Launch, resolve_launch};

    pub use conpty::Reader;

    pub struct Terminal {
        inner: conpty::Terminal,
        typed: super::Typed,
    }

    impl Terminal {
        pub fn spawn(launch: &Launch) -> std::io::Result<Self> {
            let child_env = launch.child_environment();
            let var = |name: &str| {
                child_env
                    .iter()
                    .rev()
                    .find(|(k, _)| k.eq_ignore_ascii_case(name))
                    .map(|(_, v)| OsString::from(v))
            };
            let (program, lead) = resolve_launch(&launch.program, &var, launch.cwd.as_deref())?;
            let all: Vec<OsString> = lead
                .into_iter()
                .chain(launch.args.iter().cloned())
                .collect();
            let (args, _) = goat2_engine_api::node_inspector::strip_inspector_args(
                program.as_os_str(),
                &all,
                &launch.env_set,
                false,
                launch.cwd.as_deref(),
            );
            let mut env = child_env;
            conpty::drop_inspector_node_options(&mut env);
            let inner = conpty::Terminal::spawn(&conpty::Spawn {
                program: &program,
                args: &args,
                env: &env,
                cwd: launch.cwd.as_deref(),
                cols: 80,
                rows: 24,
            })?;
            Ok(Self {
                inner,
                typed: super::Typed::default(),
            })
        }

        pub fn remember_typed(&self, data: &str, at: u64) {
            self.typed.remember(data, at);
        }

        pub fn masked(&self, transcript: &str, end: u64) -> String {
            self.typed.mask(transcript, end)
        }

        /// Nothing typed yet (output is scanned for a sign-in link only until then).
        pub fn nothing_typed(&self) -> bool {
            self.typed.is_empty()
        }

        pub fn reader(&self) -> Reader {
            self.inner.reader()
        }

        pub fn pid(&self) -> u32 {
            0
        }

        pub fn write(&self, data: &[u8]) -> std::io::Result<()> {
            self.inner.write(data)
        }

        pub fn resize(&self, cols: u16, rows: u16) -> std::io::Result<()> {
            self.inner.resize(cols, rows)
        }

        pub fn try_wait(&self) -> Option<Option<i32>> {
            self.inner.try_wait()
        }

        pub fn kill(&self) {
            self.inner.kill();
        }
    }
}

#[cfg(unix)]
mod pty {
    //! A pseudo-terminal running one ACP login command as its own session leader (so kill reaches
    //! everything it started), modeled on `goat2-engine-claude/src/auth.rs` and v1
    //! `providerLoginTerminal.ts`.

    use std::fs::File;
    use std::io::{Read, Write};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command, Stdio};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    use crate::process::{Launch, resolve_program};

    pub struct Terminal {
        master: Arc<File>,
        child: Mutex<Child>,
        pid: i32,
        cancelled: AtomicBool,
        reaped: Arc<Mutex<bool>>,
        typed: super::Typed,
    }

    pub struct Reader(Arc<File>);

    impl Reader {
        pub fn read(&self, buffer: &mut [u8]) -> std::io::Result<usize> {
            (&*self.0).read(buffer)
        }
    }

    impl Terminal {
        pub fn spawn(launch: &Launch) -> std::io::Result<Self> {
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
            // sign-in terminal in between.
            let (master, slave) = goat2_engine_api::spawn_guard::create_locked(|| {
                // SAFETY: out-pointers to stack locals; raw mut pointer coerces to macOS `*mut` and
                // Linux `*const` alike without tripping clippy.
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
                // SAFETY: openpty returned two newly opened descriptors owned exclusively here.
                let pair = unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
                for fd in [pair.0.as_raw_fd(), pair.1.as_raw_fd()] {
                    // SAFETY: fcntl on an owned descriptor.
                    if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                }
                Ok(pair)
            })?;
            // Turn off terminal echo so user-typed secrets are not echoed back by the kernel PTY;
            // only what the CLI prints itself appears in output.
            // SAFETY: termios read/write on an owned descriptor.
            unsafe {
                let mut termios: libc::termios = std::mem::zeroed();
                if libc::tcgetattr(slave.as_raw_fd(), &mut termios) == 0 {
                    termios.c_lflag &= !(libc::ECHO | libc::ECHONL);
                    libc::tcsetattr(slave.as_raw_fd(), libc::TCSANOW, &termios);
                }
            }
            goat2_engine_api::vault_fence::refuse_unasked()?;
            let child_env = launch.child_environment();
            let path_val = child_env
                .iter()
                .rev()
                .find(|(k, _)| k == "PATH")
                .map(|(_, v)| std::ffi::OsStr::new(v.as_str()));
            let resolved = resolve_program(&launch.program, path_val, launch.cwd.as_deref())?;
            let (args, _) = goat2_engine_api::node_inspector::strip_inspector_args(
                resolved.as_os_str(),
                &launch.args,
                &launch.env_set,
                false,
                launch.cwd.as_deref(),
            );
            let mut command = Command::new(resolved);
            command.args(args);
            command.env_clear();
            for (k, v) in child_env {
                command.env(k, v);
            }
            command.env("TERM", "xterm-256color");
            goat2_engine_api::node_inspector::remove_inspector_node_options(&mut command, false);
            if let Some(cwd) = &launch.cwd {
                command.current_dir(cwd);
            }
            command
                .stdin(Stdio::from(slave.try_clone()?))
                .stdout(Stdio::from(slave.try_clone()?))
                .stderr(Stdio::from(slave));
            // Kept as a pre_exec hook (allowlisted, scripts/lib/ratchet-source.ts): a sign-in CLI needs the terminal as its
            // controlling terminal, which takes setsid + TIOCSCTTY in the child, and std has no spawn option for either.
            // The hook makes std fork, and on macOS a fork while another host thread is inside a libSystem initializer can
            // kill the child before exec (goat2-engine-acp `process.rs`). Accepted: this runs only when a person signs in
            // to an ACP agent, and a killed child shows as a failed sign-in they can retry.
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
            drop(command);
            let pid = child.id() as i32;
            Ok(Self {
                master: Arc::new(File::from(master)),
                child: Mutex::new(child),
                pid,
                cancelled: AtomicBool::new(false),
                reaped: Arc::new(Mutex::new(false)),
                typed: super::Typed::default(),
            })
        }

        pub fn remember_typed(&self, data: &str, at: u64) {
            self.typed.remember(data, at);
        }

        pub fn masked(&self, transcript: &str, end: u64) -> String {
            self.typed.mask(transcript, end)
        }

        /// Nothing typed yet (output is scanned for a sign-in link only until then).
        pub fn nothing_typed(&self) -> bool {
            self.typed.is_empty()
        }

        pub fn reader(&self) -> Reader {
            Reader(Arc::clone(&self.master))
        }

        pub fn pid(&self) -> u32 {
            self.pid.max(0) as u32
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

        pub fn try_wait(&self) -> Option<Option<i32>> {
            let mut child = self.child.lock().ok()?;
            let mut reaped = self.reaped.lock().ok()?;
            if *reaped || self.cancelled.load(Ordering::SeqCst) {
                return None;
            }
            match child.try_wait() {
                Ok(Some(status)) => {
                    *reaped = true;
                    Some(status.code())
                }
                Ok(None) => None,
                Err(_) => {
                    *reaped = true;
                    Some(None)
                }
            }
        }

        pub fn kill(&self) {
            self.cancelled.store(true, Ordering::SeqCst);
            let reaped = self.reaped.lock().unwrap_or_else(|e| e.into_inner());
            if *reaped {
                return;
            }
            // SAFETY: leader is unreaped (protected by `reaped` lock), so PGID `self.pid`
            // belongs to this terminal process group.
            unsafe {
                libc::kill(-self.pid, libc::SIGTERM);
            }
            drop(reaped);
            let pid = self.pid;
            let reaped = Arc::clone(&self.reaped);
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_secs(2));
                let reaped = reaped.lock().unwrap_or_else(|e| e.into_inner());
                if *reaped {
                    return;
                }
                // SAFETY: child not yet reaped (protected by `reaped` lock) so PGID cannot be reused.
                unsafe {
                    libc::kill(-pid, libc::SIGKILL);
                }
            });
        }
    }

    impl Drop for Terminal {
        fn drop(&mut self) {
            if let Ok(mut child) = self.child.lock() {
                let mut reaped = self.reaped.lock().unwrap_or_else(|e| e.into_inner());
                if !*reaped {
                    // SAFETY: leader is unreaped so its PID/PGID cannot be reused; kill the
                    // entire process group unconditionally before waiting so grandchildren
                    // trapping SIGTERM or outliving the leader cannot survive and leak the
                    // blocking PTY reader thread.
                    unsafe {
                        libc::kill(-self.pid, libc::SIGKILL);
                    }
                    let _ = child.wait();
                    *reaped = true;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failure_details_match_v1() {
        assert_eq!(
            failure_detail("Could not sign in.", None),
            "Could not sign in."
        );
        assert_eq!(
            failure_detail("Could not sign in.", Some("  bad key  ")),
            "Could not sign in. bad key"
        );
        assert_eq!(
            failure_detail("Could not sign in", Some("x")),
            "Could not sign in. x"
        );
        let long = "y".repeat(600);
        let detail = failure_detail("D.", Some(&long));
        assert!(detail.ends_with('…') && detail.chars().count() == 3 + 500 + 1);
    }

    #[test]
    fn methods_map_as_v1_lists_them() {
        let method = |id: &str, kind: &str| ProbeAuthMethod {
            id: id.into(),
            name: id.into(),
            description: None,
            kind: kind.into(),
            command: None,
            env_var_names: Vec::new(),
            link: None,
            terminal_args: Vec::new(),
            terminal_env: BTreeMap::new(),
        };
        let listed = provider_auth_methods(&[
            method("a", "agent"),
            method("k", "env_var"),
            method("t", "terminal"),
            method(&"x".repeat(129), "agent"),
        ]);
        let ids: Vec<_> = listed
            .iter()
            .map(|m| (m.id.as_str(), m.r#type.clone()))
            .collect();
        #[cfg(any(unix, windows))]
        assert_eq!(
            ids,
            [
                ("a", ProviderAuthMethodType::Agent),
                ("k", ProviderAuthMethodType::Credentials),
                ("t", ProviderAuthMethodType::Terminal),
            ]
        );
        #[cfg(not(any(unix, windows)))]
        assert_eq!(
            ids,
            [
                ("a", ProviderAuthMethodType::Agent),
                ("k", ProviderAuthMethodType::Credentials),
            ]
        );
    }

    #[test]
    fn secrets_are_replaced_in_messages() {
        assert_eq!(
            redact(
                "bad key sk-12345678 here".into(),
                &plausible(&["sk-12345678"])
            ),
            "bad key <redacted> here"
        );
    }

    fn plausible(list: &[&str]) -> Secrets {
        let mut secrets = Secrets::default();
        secrets.add_plausible(list.iter().map(|s| (*s).to_owned()));
        secrets
    }

    /// Fix round 2, finding 3: short values are not plausibly secret and stay; a value inside a
    /// longer one leaves no fragment of the longer one.
    #[test]
    fn only_plausible_secrets_are_replaced_longest_first() {
        assert_eq!(
            redact(
                "Missing API key for openai auth, mode 1.".into(),
                &plausible(&["openai", "1", ""])
            ),
            "Missing API key for openai auth, mode 1."
        );
        assert_eq!(
            redact(
                "a sk-live-123456 b sk-live-123456-extra c".into(),
                &plausible(&["sk-live-123456", "sk-live-123456-extra", "sk-live-123456"])
            ),
            "a <redacted> b <redacted> c"
        );
    }

    /// Fix round 3, finding 2: a value the person typed into a secret field is replaced
    /// whatever its length; the 8-character floor is for instance and inherited values only.
    #[test]
    fn values_the_person_gave_are_replaced_at_any_length() {
        let mut secrets = plausible(&["abc123"]);
        secrets.add_given(["pin42".to_owned(), String::new()]);
        assert_eq!(
            redact("bad key pin42 for abc123".into(), &secrets),
            "bad key <redacted> for abc123"
        );
        let run = SignInRun::new(SignInAction::Discover);
        run.keep_given(["pin42".to_owned()]);
        let EngineError::StartFailed(detail) = run.agent_failure("D.", "bad key pin42", None)
        else {
            panic!("a start failure");
        };
        assert_eq!(detail, "D. bad key <redacted>");
    }

    /// Fix round 3, finding 4: percent-encoded and JSON-escaped echoes are replaced too.
    #[test]
    fn encoded_echoes_are_replaced() {
        let secret = "https://u:sk-live/x?a=1&b=\"q\"";
        let secrets = plausible(&[secret]);
        for echo in [
            "https%3A%2F%2Fu%3Ask-live%2Fx%3Fa%3D1%26b%3D%22q%22",
            "https%3a%2f%2fu%3ask-live%2fx%3fa%3d1%26b%3d%22q%22",
            "https://u:sk-live/x?a=1&b=\\\"q\\\"",
        ] {
            assert_eq!(
                redact(format!("baseUrl={echo}."), &secrets),
                "baseUrl=<redacted>.",
                "{echo}"
            );
        }
        // The password of a URL-valued secret on its own.
        let url = plausible(&["https://u:sk-live-review-123456@proxy.invalid/v1"]);
        assert_eq!(
            redact("key=sk-live-review-123456 user u".into(), &url),
            "key=<redacted> user u"
        );
        assert!(url.found_in("https://proxy.invalid/login?key=sk-live-review-123456"));
    }

    /// Fix round 3, finding 3: inherited values whose names look secret, and URLs with user
    /// info, are kept; other values are not.
    #[test]
    fn inherited_values_that_look_secret_are_kept() {
        let vars = [
            ("OPENAI_API_KEY", "sk-inherited-1"),
            ("github_token", "ghp-inherited-2"),
            ("MY_SECRET", "s3"),
            ("DB_PASSWORD", "pw-inherited-4"),
            ("AWS_CREDENTIALS_FILE", "/creds"),
            ("PROXY", "https://u:p@proxy.invalid/"),
            ("HOME", "/Users/me"),
            ("BASE_URL", "https://proxy.invalid/v1"),
        ]
        .map(|(k, v)| (k.to_owned(), v.to_owned()));
        assert_eq!(
            inherited_secrets(vars),
            [
                "sk-inherited-1",
                "ghp-inherited-2",
                "s3",
                "pw-inherited-4",
                "/creds",
                "https://u:p@proxy.invalid/"
            ]
        );
        let run = SignInRun::new(SignInAction::Discover);
        run.keep_launch_secrets([("XAI_API_KEY".to_owned(), "xai-inherited-123".to_owned())]);
        let EngineError::StartFailed(detail) =
            run.agent_failure("D.", "key xai-inherited-123 refused", None)
        else {
            panic!("a start failure");
        };
        assert_eq!(detail, "D. key <redacted> refused");
    }

    /// Fix round 3, finding 1: a link with user info, one holding a run secret (also
    /// percent-encoded), or one on a line that is no sign-in prompt is never published.
    #[test]
    fn sign_in_links_never_carry_secrets_or_come_from_other_lines() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let into = Arc::clone(&seen);
        let run = SignInRun::new(SignInAction::Authenticate {
            method_id: "cline".into(),
        })
        .on_link(move |url, _| into.lock().unwrap().push(url.to_owned()));
        run.keep_secrets(["sk-live-review-123456".to_owned()]);
        run.authenticating(true);
        for line in [
            "[agent] using base url https://proxy.invalid/v1",
            "[acp/auth] Sign in at https://u:pass@proxy.invalid/login",
            "[acp/auth] Sign in at https://u@proxy.invalid/login",
            "Log in: https://proxy.invalid/login?token=sk-live-review-123456",
            "Log in: https://proxy.invalid/login?token=sk%2Dlive%2Dreview%2D123456",
            "[acp/auth] https://example.com/device?user_code=AB12-CD34",
        ] {
            run.stderr_line(line);
        }
        assert_eq!(
            *seen.lock().unwrap(),
            ["https://example.com/device?user_code=AB12-CD34"]
        );
        assert!(sign_in_prompt("Then sign in at https://x.invalid/a"));
        assert!(!sign_in_prompt("proxy https://x.invalid/login"));
    }

    /// Fix round 2, finding 2: the agent's text is redacted before v1's 500-character cut, so a
    /// value crossing the cut leaves nothing of itself.
    #[test]
    fn a_value_crossing_the_cut_is_replaced_whole() {
        let secret = format!("https://u:sk-live-{}@proxy.invalid/x", "A".repeat(600));
        let run = SignInRun::new(SignInAction::Discover);
        run.keep_secrets([secret.clone(), "short".to_owned()]);
        let details = serde_json::json!({"details": format!("bad baseUrl '{secret}' (short)")});
        let EngineError::StartFailed(detail) =
            run.agent_failure("Could not sign in.", "Internal error", Some(&details))
        else {
            panic!("a start failure");
        };
        assert_eq!(
            detail,
            "Could not sign in. Internal error: bad baseUrl '<redacted>' (short)"
        );
        assert_eq!(run.take(), Some(Err(detail)));
    }

    /// P2-B sign-in fix round: Qwen Code 0.29.0 answers a failed `authenticate` with
    /// "Internal error" and the reason in `data.details`; the detail shows that reason.
    #[test]
    fn an_agents_error_data_follows_its_message() {
        let details = serde_json::json!({"details": "Missing API key for openai auth."});
        assert_eq!(
            failure_detail(
                "The ACP agent could not complete sign-in.",
                Some(&error_text("Internal error", Some(&details)))
            ),
            "The ACP agent could not complete sign-in. Internal error: Missing API key for openai auth."
        );
        let message = serde_json::json!({"message": "token expired"});
        assert_eq!(
            error_text("Failed.", Some(&message)),
            "Failed. token expired"
        );
        let text = serde_json::json!("quota reached");
        assert_eq!(
            error_text("Internal error", Some(&text)),
            "Internal error: quota reached"
        );
        // Nothing to add: no data, data without text, or the same text.
        assert_eq!(error_text(" bad key ", None), "bad key");
        assert_eq!(
            error_text("bad key", Some(&serde_json::json!({"code": 1}))),
            "bad key"
        );
        assert_eq!(
            error_text("bad key", Some(&serde_json::json!("bad key"))),
            "bad key"
        );
        assert_eq!(error_text("", Some(&text)), "quota reached");
        // The 500-character cut applies to the whole text.
        let long = serde_json::json!({"details": "z".repeat(600)});
        let detail = failure_detail("D.", Some(&error_text("Internal error", Some(&long))));
        assert!(detail.ends_with('…') && detail.chars().count() == 3 + 500 + 1);
    }

    /// Cline 3.0.76's device-code login prints these lines on stderr and sends no elicitation.
    #[test]
    fn sign_in_links_and_device_codes_are_read_from_stderr_lines() {
        assert_eq!(
            stderr_sign_in_url("[acp/auth] https://authkit.cline.bot/device?user_code=HFDJ-KZGB"),
            Some("https://authkit.cline.bot/device?user_code=HFDJ-KZGB".into())
        );
        assert_eq!(
            stderr_sign_in_url("Open (https://example.com/login). then"),
            Some("https://example.com/login".into())
        );
        for ignored in [
            "[acp/auth] Starting OAuth login for cline…",
            "Open http://example.com/device",
            "Open https:// now",
            "Open https://[::1/login",
            "ftp://example.com https:/broken",
        ] {
            assert_eq!(stderr_sign_in_url(ignored), None, "{ignored}");
        }
        assert_eq!(
            stderr_sign_in_url(&format!("https://example.com/{}", "a".repeat(2_100))),
            None
        );
        assert_eq!(
            device_code("[acp/auth] Enter this code in your browser: HFDJ-KZGB"),
            Some("HFDJ-KZGB".into())
        );
        for ignored in [
            "[acp/auth] https://authkit.cline.bot/device?user_code=HFDJ-KZGB",
            "exit code: 1",
            "error code: E-500x",
            "error code: E-500",
            "Error code: ABCD-1234",
            "Enter this code: ABCDEFGH",
            "something else: AB12-CD34",
        ] {
            assert_eq!(device_code(ignored), None, "{ignored}");
        }
    }

    /// Only while `authenticate` runs, the first link only, the code added once it is seen.
    #[test]
    fn a_sign_in_run_reports_the_first_link_while_authenticate_runs() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let into = Arc::clone(&seen);
        let run = SignInRun::new(SignInAction::Authenticate {
            method_id: "cline".into(),
        })
        .on_link(move |url, code| {
            into.lock()
                .unwrap()
                .push((url.to_owned(), code.map(str::to_owned)));
        });
        run.stderr_line("Sign in at https://example.com/before");
        run.authenticating(true);
        run.stderr_line("Sign in at https://example.com/first");
        run.stderr_line("Sign in at https://example.com/second");
        run.stderr_line("Enter this code in your browser: AB12-CD34");
        run.authenticating(false);
        run.stderr_line("Sign in at https://example.com/after");
        assert_eq!(
            *seen.lock().unwrap(),
            [
                ("https://example.com/first".to_owned(), None),
                (
                    "https://example.com/first".to_owned(),
                    Some("AB12-CD34".to_owned())
                ),
            ]
        );
    }

    /// Final review of c36434a8a6, finding 4: a credentials step lists each name once and is
    /// never built for a name the host could not keep or an agent could not get.
    #[test]
    fn credential_steps_ask_only_for_names_that_can_be_set() {
        let names = |list: &[&str]| list.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            credential_names(&names(&["MOCK_API_KEY", "_B2", "MOCK_API_KEY"])),
            Ok(names(&["MOCK_API_KEY", "_B2"]))
        );
        for bad in [
            "PATH",
            "Path",
            "CODEX_HOME",
            "CLAUDE_CONFIG_DIR",
            "GOAT2_HOST_TOKEN",
            "GOAT2_PASSKEY_BRIDGE_TOKEN",
            "GOAT2_PASSKEY_BRIDGE_SOCKET",
            "GOAT2_PASSKEY_HELPER",
            "GOAT2_DATA_DIR",
            "GOAT_AGENT",
            "T3CODE_X",
            "CODEX_THREAD_ID",
            "",
            "1KEY",
            "MY-KEY",
            "KEY NAME",
            " KEY",
            "KÉY",
            &"K".repeat(129),
        ] {
            assert_eq!(
                credential_names(&names(&["OK_KEY", bad])),
                Err(UNSETTABLE_NAME.to_owned()),
                "{bad:?}"
            );
        }
        assert!(settable_credential_name(&"K".repeat(128)));
    }
}
