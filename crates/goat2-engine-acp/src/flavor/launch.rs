//! How an agent is started, signed in and reopened, and what its account showed.

use std::path::PathBuf;

use goat2_contracts::ServerProviderModel;

/// The command that starts the agent.
#[derive(Clone, PartialEq, Eq)]
pub struct LaunchCommand {
    pub program: PathBuf,
    pub args: Vec<String>,
    /// Set on top of the inherited environment (minus the host identity).
    pub env: Vec<(String, String)>,
    /// Removed from the inherited environment.
    pub env_remove: Vec<String>,
}

/// The names of `variables`, for Debug: the values can be credentials and are never printed.
fn names(variables: &[(String, String)]) -> Vec<&String> {
    variables.iter().map(|(name, _)| name).collect()
}

/// `env` carries credentials (API keys): Debug names the variables and leaves their values out,
/// as for AntigravityLaunch (round 7 part 5a.6).
impl std::fmt::Debug for LaunchCommand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LaunchCommand")
            .field("program", &self.program)
            .field("args", &self.args)
            .field("env_names", &names(&self.env))
            .field("env_remove", &self.env_remove)
            .finish()
    }
}

impl LaunchCommand {
    pub fn new(
        program: impl Into<PathBuf>,
        args: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        Self {
            program: program.into(),
            args: args.into_iter().map(Into::into).collect(),
            env: Vec::new(),
            env_remove: Vec::new(),
        }
    }

    pub fn env(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.env.push((name.into(), value.into()));
        self
    }
}

/// The environment the agent process runs with: the launch's variables over the inherited ones.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct AgentEnv {
    pub set: Vec<(String, String)>,
    pub removed: Vec<String>,
    pub removed_prefixes: Vec<String>,
}

/// Names only, as [LaunchCommand]'s Debug: the values can be credentials.
impl std::fmt::Debug for AgentEnv {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AgentEnv")
            .field("set_names", &names(&self.set))
            .field("removed", &self.removed)
            .field("removed_prefixes", &self.removed_prefixes)
            .finish()
    }
}

impl AgentEnv {
    pub fn get(&self, name: &str) -> Option<String> {
        if let Some((_, value)) = self.set.iter().rev().find(|(n, _)| n == name) {
            return Some(value.clone());
        }
        if self.removed.iter().any(|n| n == name)
            || self.removed_prefixes.iter().any(|p| name.starts_with(p))
        {
            return None;
        }
        std::env::var(name).ok()
    }
}

/// The interactive CLI's arguments that reopen a session in a terminal
/// ([AcpFlavor::terminal_resume](super::AcpFlavor::terminal_resume)).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalResume {
    /// Everything after the program: runtime-mode flags, then the resume flag and the id.
    pub args: Vec<String>,
    /// What a terminal listing shows after the program: the resume flag and the id only.
    pub display_args: Vec<String>,
}

/// How and when to authenticate (v1 `authMethodId`, `authenticateEagerly`, `authenticateOnAuthRequired`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthPolicy {
    /// Authenticate only when session setup answers -32000, with this method or the first
    /// agent-type method (v1 `selectAcpAgentAuthMethod`).
    OnRequired { method_id: Option<String> },
    /// Authenticate before opening the session (Antigravity picks its credential source this way).
    Eager { method_id: String },
}

/// How a failed `authenticate` is reported (v1 `requiresSignIn`, adapter.ts:8419).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthFailure {
    /// The driver's own report.
    Default,
    /// The person must sign in; the message is shown with the sign-in request.
    SignIn(String),
    /// A plain start failure, no sign-in request.
    Plain,
}

/// Which call reopens a saved session (v1 `resumeMethod`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResumeMethod {
    Load,
    Resume,
}

/// Client capabilities a flavor advertises in `initialize`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClientCaps {
    pub read_text_file: bool,
    pub write_text_file: bool,
    pub terminal: bool,
}

/// What sessions showed about a provider account (v1 Antigravity's session-fed draft).
#[derive(Debug, Clone, PartialEq)]
pub enum ObservedAccount {
    /// A session opened: signed in, with the models it listed and the agent's version.
    SignedIn {
        models: Vec<ServerProviderModel>,
        version: Option<String>,
        can_logout: bool,
        email: Option<String>,
        plan: Option<String>,
    },
    /// A session asked for sign-in.
    SignedOut,
}
