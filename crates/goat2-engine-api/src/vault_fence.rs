//! Starting an agent through GOAT's Vault fence launcher (`goat2-sandbox-exec --vault-fence --agent-stdio`).
//!
//! The host builds the policy and decides whether a session gets one. A driver starts the launcher with the
//! agent's program and arguments, and [FenceRequest::confirm] sends the policy and reads the launcher's answer.
//! The agent's standard input and output carry both, so the driver uses them only after the answer. This crate
//! does not know what the policy says or what a refusal code means.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// The code of a launcher file that does not exist.
pub const LAUNCHER_MISSING: &str = "launcher_missing";
/// The code recorded on a system that has no launcher at all (Windows).
pub const UNSUPPORTED: &str = "unsupported";

/// How long a launcher may take from its start to its answer, its exit after a refusal included.
pub const FENCE_START_TIMEOUT: Duration = Duration::from_secs(15);

/// The longest answer a launcher gives, its newline included.
const MAX_STATUS_BYTES: usize = 128;

/// What became of the fence of one session's agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FenceOutcome {
    /// The launcher put the fence up and then became the agent.
    Enforced,
    /// The agent runs without a fence.
    Unavailable { code: String },
}

/// The host's request to start one session's agent behind the fence.
///
/// Clones share the slot for the outcome, so the host keeps a clone and reads [Self::outcome] once the session
/// has started. A driver that does not know the fence leaves the slot empty, which the host must read as "no
/// fence". Use a new request for every session.
#[derive(Clone)]
pub struct FenceRequest {
    launcher: PathBuf,
    policy: Arc<[u8]>,
    plain_start_codes: Arc<[String]>,
    outcome: Arc<OnceLock<FenceOutcome>>,
}

impl FenceRequest {
    /// `launcher` is an absolute path. After a refusal with one of `plain_start_codes` the agent may start
    /// without the fence. Every other refusal fails the start.
    pub fn new(
        launcher: impl Into<PathBuf>,
        policy: impl Into<Arc<[u8]>>,
        plain_start_codes: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        Self {
            launcher: launcher.into(),
            policy: policy.into(),
            plain_start_codes: plain_start_codes.into_iter().map(Into::into).collect(),
            outcome: Arc::default(),
        }
    }

    pub fn launcher(&self) -> &Path {
        &self.launcher
    }

    pub fn allows_plain_start(&self, code: &str) -> bool {
        self.plain_start_codes.iter().any(|allowed| allowed == code)
    }

    /// None until an engine started the agent, or decided to start it without the fence.
    pub fn outcome(&self) -> Option<&FenceOutcome> {
        self.outcome.get()
    }

    /// Record what became of the fence. The first outcome stays. False when the slot already says the fence is
    /// enforced and `outcome` is weaker: an agent with that outcome must not run for this request.
    #[must_use]
    pub fn record(&self, outcome: FenceOutcome) -> bool {
        match self.outcome.set(outcome) {
            Ok(()) => true,
            Err(outcome) => {
                outcome == FenceOutcome::Enforced
                    || self.outcome() != Some(&FenceOutcome::Enforced)
            }
        }
    }

    /// The same request with a slot of its own, for a process that may never serve the session.
    pub fn with_own_slot(&self) -> Self {
        Self {
            outcome: Arc::default(),
            ..self.clone()
        }
    }

    /// What goes between the launcher and the agent's program on the command line.
    pub const fn launcher_args() -> [&'static str; 3] {
        ["--vault-fence", "--agent-stdio", "--"]
    }

    /// Whether the launcher file does not exist. Any other problem with it shows when it is started.
    pub fn launcher_is_missing(&self) -> bool {
        std::fs::metadata(&self.launcher)
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
    }

    /// Record a start without the fence for `code`, if this request allows one.
    pub fn admit_plain_start(&self, code: &str) -> Result<(), FenceStartError> {
        if !self.allows_plain_start(code) {
            return Err(FenceStartError::Refused {
                code: code.to_owned(),
            });
        }
        let outcome = FenceOutcome::Unavailable {
            code: code.to_owned(),
        };
        if self.record(outcome) {
            Ok(())
        } else {
            Err(FenceStartError::Lost)
        }
    }

    /// Send the policy to a launcher that was just started and wait for its answer.
    ///
    /// Nothing else is written to `stdin`, and nothing beyond the answer is read from `stdout`, so after
    /// [FenceAnswer::Started] both belong to the agent. After [FenceAnswer::Refused] the launcher closed its
    /// output, and the caller waits for its exit. The caller bounds the time ([FENCE_START_TIMEOUT]) and ends the
    /// process group on every error.
    pub async fn confirm(
        &self,
        stdin: &mut (impl AsyncWrite + Unpin),
        stdout: &mut (impl AsyncRead + Unpin),
    ) -> Result<FenceAnswer, FenceStartError> {
        let send = async {
            let length = format!("{}\n", self.policy.len());
            stdin.write_all(length.as_bytes()).await?;
            stdin.write_all(&self.policy).await?;
            stdin.flush().await
        };
        let (line, sent) = {
            let read = read_status_line(stdout);
            tokio::pin!(send, read);
            let mut sent = None;
            let line = loop {
                // The write first: a launcher that got the whole policy may answer at once.
                tokio::select! {
                    biased;
                    result = &mut send, if sent.is_none() => sent = Some(result.is_ok()),
                    line = &mut read => break line?,
                }
            };
            (line, sent == Some(true))
        };
        if line == b"exec" {
            // Without the whole policy the launcher cannot have put the fence up, and the rest of it would
            // reach the agent.
            return if sent {
                Ok(FenceAnswer::Started)
            } else {
                Err(FenceStartError::UnexpectedAnswer)
            };
        }
        let code = line
            .strip_prefix(b"fence:")
            .and_then(|code| std::str::from_utf8(code).ok())
            .filter(|code| is_code(code))
            .ok_or(FenceStartError::UnexpectedAnswer)?;
        // One line and nothing else. A pipe that stays open means that something still runs.
        let mut more = [0u8; 1];
        match stdout.read(&mut more).await {
            Ok(0) => Ok(FenceAnswer::Refused {
                code: code.to_owned(),
            }),
            _ => Err(FenceStartError::UnexpectedAnswer),
        }
    }
}

/// A code goes into messages, so it may only look like one.
fn is_code(code: &str) -> bool {
    !code.is_empty()
        && code
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

/// One line without its newline, read byte by byte because what follows belongs to the agent.
async fn read_status_line(
    stdout: &mut (impl AsyncRead + Unpin),
) -> Result<Vec<u8>, FenceStartError> {
    let mut line = Vec::new();
    loop {
        let mut byte = [0u8; 1];
        match stdout.read(&mut byte).await {
            Ok(0) | Err(_) => return Err(FenceStartError::Closed),
            Ok(_) if byte[0] == b'\n' => return Ok(line),
            Ok(_) => line.push(byte[0]),
        }
        if line.len() >= MAX_STATUS_BYTES {
            return Err(FenceStartError::UnexpectedAnswer);
        }
    }
}

/// Paths and policies stay out of logs. The codes are fixed words.
impl std::fmt::Debug for FenceRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FenceRequest")
            .field("launcher", &"<redacted>")
            .field("policy", &"<redacted>")
            .field("plain_start_codes", &self.plain_start_codes)
            .field("outcome", &self.outcome())
            .finish()
    }
}

/// Whether two requests ask for the same fence. What became of them does not count.
impl PartialEq for FenceRequest {
    fn eq(&self, other: &Self) -> bool {
        self.launcher == other.launcher
            && self.policy == other.policy
            && self.plain_start_codes == other.plain_start_codes
    }
}

impl Eq for FenceRequest {}

/// A launcher's answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FenceAnswer {
    /// The agent is running behind the fence.
    Started,
    /// Nothing was started.
    Refused { code: String },
}

/// Why a start behind the fence failed, in words for the person. Holds nothing the launcher wrote except a code.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FenceStartError {
    #[error(
        "GOAT could not protect its saved secrets from the agent ({code}), so the agent was not started."
    )]
    Refused { code: String },
    #[error(
        "GOAT could protect its saved secrets from this agent before and now cannot, so the agent was not started again. Start a new session."
    )]
    Lost,
    #[error("GOAT's sandbox launcher did not answer in time, so the agent was stopped.")]
    TimedOut,
    #[error("GOAT's sandbox launcher ended without an answer, so the agent was not started.")]
    Closed,
    #[error("GOAT's sandbox launcher gave an unexpected answer, so the agent was stopped.")]
    UnexpectedAnswer,
    #[error("GOAT's sandbox launcher could not be started ({0}), so the agent was not started.")]
    LauncherFailed(std::io::ErrorKind),
}

impl FenceStartError {
    /// The fence failure inside a spawn error, if that is what it is. Trying another program does not help then.
    pub fn of(error: &std::io::Error) -> Option<&Self> {
        error.get_ref()?.downcast_ref()
    }
}

impl From<FenceStartError> for std::io::Error {
    fn from(error: FenceStartError) -> Self {
        Self::other(error)
    }
}

#[cfg(test)]
#[path = "vault_fence_tests.rs"]
mod tests;
