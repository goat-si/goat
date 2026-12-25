//! Why a start behind the fence failed.

use std::path::PathBuf;

/// The reason, in words for the person. Apart from a code it holds nothing the launcher wrote.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FenceFailure {
    #[error(
        "GOAT could not protect its saved secrets from this program ({code}), so it was not started."
    )]
    Refused { code: String },
    #[error("GOAT's sandbox launcher could not be started ({0}), so the program was not started.")]
    LauncherFailed(std::io::ErrorKind),
    #[error("GOAT's sandbox launcher did not answer in time, so the program was stopped.")]
    TimedOut,
    #[error("GOAT's sandbox launcher ended without an answer, so the program was not started.")]
    Closed,
    #[error("GOAT's sandbox launcher gave an unexpected answer, so the program was stopped.")]
    UnexpectedAnswer,
    #[error(
        "GOAT could not confirm that this agent runs behind the Vault fence. Start a new session."
    )]
    NotConfirmed,
    #[error(
        "GOAT tried to use one Vault fence request for two starts, so the program was not started."
    )]
    AlreadyUsed,
    #[error(
        "GOAT is installing, updating or removing a provider's program, and nothing starts behind the Vault fence until that is done. Try again then."
    )]
    InstallRuns,
    #[error(
        "Agents can change {}, so GOAT does not start it while the Vault fence is on.",
        .program.display()
    )]
    AgentWritable { program: PathBuf },
}

impl FenceFailure {
    /// The fixed word for this reason: the launcher's own after a refusal.
    pub fn code(&self) -> &str {
        match self {
            Self::Refused { code } => code,
            Self::LauncherFailed(_) => "launcher_failed",
            Self::TimedOut => "launcher_timed_out",
            Self::Closed => "launcher_closed",
            Self::UnexpectedAnswer => "launcher_unexpected_answer",
            Self::NotConfirmed => "not_confirmed",
            Self::AlreadyUsed => "request_already_used",
            Self::InstallRuns => "provider_install_runs",
            Self::AgentWritable { .. } => "program_agent_writable",
        }
    }
}

/// A failed start. Its text is for the person. [Self::detail] is for the host's log.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{failure}")]
pub struct FenceStartError {
    pub failure: FenceFailure,
    detail: String,
}

impl FenceStartError {
    pub fn new(failure: FenceFailure, detail: impl Into<String>) -> Self {
        Self {
            failure,
            detail: detail.into(),
        }
    }

    /// A refusal by the host or the launcher. `detail` says which step or path it was about.
    pub fn refused(code: impl Into<String>, detail: impl Into<String>) -> Self {
        Self::new(FenceFailure::Refused { code: code.into() }, detail)
    }

    /// What the launcher or the host said about it, or nothing. It can name paths, so it belongs in the log.
    pub fn detail(&self) -> &str {
        &self.detail
    }

    /// The fence failure inside a start error, if that is what it is. Trying another program does not help then.
    pub fn of(error: &std::io::Error) -> Option<&Self> {
        error.get_ref()?.downcast_ref()
    }
}

impl From<FenceFailure> for FenceStartError {
    fn from(failure: FenceFailure) -> Self {
        Self::new(failure, "")
    }
}

impl From<FenceStartError> for std::io::Error {
    fn from(error: FenceStartError) -> Self {
        Self::other(error)
    }
}
