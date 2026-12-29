//! Single-process ACP sign-in run tracking: action, outcome, stderr link watcher, and redacted
//! failure recording.

use std::sync::Mutex;

use goat2_engine_api::EngineError;
use serde_json::Value;

use super::redaction::{
    Secrets, device_code, error_text, failure_detail, inherited_secrets, redact, sign_in_prompt,
    stderr_sign_in_url,
};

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
/// [crate::engine::AcpEngineFactory::with_sign_in]. The engine records a v1 failure detail or an
/// outcome here.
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
    /// run from [super::MIN_REDACTED_CHARS] characters on, and never part of a published sign-in
    /// link.
    pub(super) fn keep_secrets(&self, values: impl IntoIterator<Item = String>) {
        self.secrets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .add_plausible(values);
    }

    /// Values the person typed into secret fields: replaced whatever their length.
    pub(super) fn keep_given(&self, values: impl IntoIterator<Item = String>) {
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

    pub(super) fn take(&self) -> Option<Result<SignInOutcome, String>> {
        self.result.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    /// Called only on a silent transport exit before the first initialize response.
    pub(crate) fn discard_initialize_failure(&self) {
        self.take();
    }
}
