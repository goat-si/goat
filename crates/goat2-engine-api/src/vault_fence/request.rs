//! The policy of one start and what became of it.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use super::watch::Ticket;
use super::{FenceFailure, FenceStartError, StartWatch};

/// What became of the fence of one start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FenceOutcome {
    /// The launcher put the fence up and the engine then completed its handshake with the agent.
    Confirmed,
    /// No fenced agent serves this request, or none does any more.
    Failed { code: String },
}

/// How far one start got.
#[derive(Debug, Default)]
// Windows has no launcher, so nothing starts there.
#[cfg_attr(not(unix), allow(dead_code))]
enum Slot {
    #[default]
    Unused,
    /// The launcher was started and has not answered.
    Asked,
    /// The launcher said `exec`: the fence is up and the program was about to start.
    Exec,
    Confirmed,
    Failed(String),
}

/// The host's request to start one program behind the fence.
///
/// It is good for one start. Clones share the record of that start, so the host keeps a clone and reads [Self::outcome]
/// later. A driver that may start several processes for one session uses [Self::attempt] for each of them and names the
/// one that serves the session with [Self::adopt].
#[derive(Clone)]
pub struct FenceRequest {
    launcher: PathBuf,
    policy: Arc<[u8]>,
    /// See [Self::with_compiled_profile].
    compiled: Option<Arc<[u8]>>,
    start: Arc<Start>,
    /// Set by [Self::watched].
    watch: Option<StartWatch>,
}

/// What the clones of a request share.
#[derive(Default)]
struct Start {
    slot: Mutex<Slot>,
    /// Keeps the watch of an unused request from being over.
    #[cfg_attr(not(unix), allow(dead_code))]
    ticket: Mutex<Option<Ticket>>,
}

impl FenceRequest {
    /// `launcher` is an absolute path. `policy` is passed on as it is.
    pub fn new(launcher: impl Into<PathBuf>, policy: impl Into<Arc<[u8]>>) -> Self {
        Self {
            launcher: launcher.into(),
            policy: policy.into(),
            compiled: None,
            start: Arc::default(),
            watch: None,
        }
    }

    /// Send the launcher a profile that [super::compile_profile] gave for this policy earlier. The launcher uses it only when it
    /// is the one it would compile itself now, so this makes a start faster and changes nothing else.
    pub fn with_compiled_profile(self, compiled: Option<Arc<[u8]>>) -> Self {
        Self { compiled, ..self }
    }

    pub(super) fn has_compiled_profile(&self) -> bool {
        self.compiled.is_some()
    }

    /// For a start that the host counts as running until its program has ended. Called before the request is given away.
    /// The watch covers its clones and every [Self::attempt] too.
    pub fn watched(self) -> (Self, StartWatch) {
        let watch = StartWatch::default();
        let request = Self {
            start: Arc::new(Start::watched_by(&watch)),
            watch: Some(watch.clone()),
            ..self
        };
        (request, watch)
    }

    /// The same fence for another start, with a record of its own. When the watch of this request is over, the host may have
    /// changed what has to be protected, so the new one starts nothing.
    pub fn attempt(&self) -> Self {
        let start = self.watch.as_ref().map(Start::watched_by);
        Self {
            start: Arc::new(start.unwrap_or_default()),
            ..self.clone()
        }
    }

    /// None while nothing is certain. The host must read that as "no fence".
    pub fn outcome(&self) -> Option<FenceOutcome> {
        match &*self.slot() {
            Slot::Unused | Slot::Asked | Slot::Exec => None,
            Slot::Confirmed => Some(FenceOutcome::Confirmed),
            Slot::Failed(code) => Some(FenceOutcome::Failed { code: code.clone() }),
        }
    }

    /// The engine completed its handshake with the program of this start.
    ///
    /// The launcher's own answer cannot say that, because it comes just before the program starts. Without that answer
    /// the program did not come from the launcher, so this records a failure and the caller must end it.
    pub fn record_confirmed(&self) -> Result<(), FenceStartError> {
        let mut slot = self.slot();
        match &*slot {
            Slot::Exec | Slot::Confirmed => {
                *slot = Slot::Confirmed;
                Ok(())
            }
            Slot::Unused | Slot::Asked => {
                *slot = Slot::Failed(FenceFailure::NotConfirmed.code().to_owned());
                Err(FenceFailure::NotConfirmed.into())
            }
            Slot::Failed(_) => Err(FenceFailure::NotConfirmed.into()),
        }
    }

    /// The fence of this start no longer counts. The first failure stays, and nothing confirms the request afterwards.
    pub fn record_failed(&self, code: &str) {
        let mut slot = self.slot();
        if !matches!(*slot, Slot::Failed(_)) {
            *slot = Slot::Failed(code.to_owned());
        }
    }

    /// `attempt` serves the session of this request from now on, also in place of an earlier one.
    ///
    /// On an error the session has no confirmed fence any more and the caller must end it. That happens when the attempt
    /// is not confirmed, has another launcher or policy, or when this request failed before.
    pub fn adopt(&self, attempt: &Self) -> Result<(), FenceStartError> {
        // Read first: both may share one record, and it is locked only once at a time.
        let confirmed = self == attempt && attempt.outcome() == Some(FenceOutcome::Confirmed);
        let mut slot = self.slot();
        if matches!(*slot, Slot::Failed(_)) {
            return Err(FenceFailure::NotConfirmed.into());
        }
        if confirmed {
            *slot = Slot::Confirmed;
            Ok(())
        } else {
            *slot = Slot::Failed(FenceFailure::NotConfirmed.code().to_owned());
            Err(FenceFailure::NotConfirmed.into())
        }
    }

    /// A program and the arguments that come before those of any other, for somebody else who starts programs behind this fence, as
    /// often as they like. The policy is written to `folder`, which no agent sees.
    ///
    /// Nobody confirms such a start: the launcher runs the program behind the fence or not at all. As long as this request is
    /// held and not used, the host counts it as running.
    #[cfg(unix)]
    pub fn for_another_starter(&self, folder: &Path) -> std::io::Result<(String, Vec<String>)> {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        /// The launcher takes the policy from an open file, and most programs that start others cannot give it one.
        const OPEN_AND_START: &str = "exec 3<\"$1\" || exit 126; shift; exec \"$@\"";
        let policy = folder.join("policy.json");
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&policy)?;
        file.write_all(&self.policy)?;
        let text = |path: &Path| {
            let text = path.to_str().map(str::to_owned);
            text.ok_or_else(|| std::io::Error::other("the path is not text"))
        };
        let (policy, launcher) = (text(&policy)?, text(&self.launcher)?);
        let fixed = ["--vault-fence", "--policy-fd", "3", "--"].map(str::to_owned);
        let mut arguments = vec![
            "-c".to_owned(),
            OPEN_AND_START.to_owned(),
            "goat2".to_owned(),
        ];
        arguments.extend([policy, launcher]);
        arguments.extend(fixed);
        Ok(("/bin/sh".to_owned(), arguments))
    }

    pub(super) fn launcher(&self) -> &Path {
        &self.launcher
    }

    /// What the launcher reads first: the policy, and the compiled profile when there is one.
    #[cfg(unix)]
    pub(super) fn message(&self) -> Vec<u8> {
        let mut message = framed(&self.policy);
        if let Some(compiled) = &self.compiled {
            message.extend(framed(compiled));
        }
        message
    }

    /// Use this request for a start. A second start would make the record of the first one wrong.
    #[cfg(unix)]
    pub(super) fn claim(&self) -> Result<(), FenceStartError> {
        let mut slot = self.slot();
        if !matches!(*slot, Slot::Unused) {
            return Err(FenceFailure::AlreadyUsed.into());
        }
        *slot = Slot::Asked;
        Ok(())
    }

    /// The launcher runs as process `id`, or was not started.
    #[cfg(unix)]
    pub(super) fn launched(&self, id: Option<u32>) {
        let mut ticket = (self.start.ticket.lock()).unwrap_or_else(PoisonError::into_inner);
        if let (Some(ticket), Some(id)) = (ticket.take(), id) {
            ticket.started(id);
        }
    }

    #[cfg(unix)]
    pub(super) fn launcher_said_exec(&self) {
        let mut slot = self.slot();
        if matches!(*slot, Slot::Asked) {
            *slot = Slot::Exec;
        }
    }

    fn slot(&self) -> MutexGuard<'_, Slot> {
        // Every change is one assignment, so a panic elsewhere leaves a valid record.
        (self.start.slot.lock()).unwrap_or_else(PoisonError::into_inner)
    }
}

/// A decimal length, a newline and the bytes.
#[cfg(unix)]
pub(super) fn framed(bytes: &[u8]) -> Vec<u8> {
    let mut out = format!("{}\n", bytes.len()).into_bytes();
    out.extend_from_slice(bytes);
    out
}

impl Start {
    fn watched_by(watch: &StartWatch) -> Self {
        let ticket = watch.ticket();
        let slot = if ticket.is_some() {
            Slot::Unused
        } else {
            Slot::Failed(FenceFailure::AlreadyUsed.code().to_owned())
        };
        Self {
            slot: Mutex::new(slot),
            ticket: Mutex::new(ticket),
        }
    }
}

/// Paths and policies stay out of logs. The codes are fixed words.
impl std::fmt::Debug for FenceRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FenceRequest")
            .field("launcher", &"<redacted>")
            .field("policy", &"<redacted>")
            .field("outcome", &self.outcome())
            .finish()
    }
}

/// Whether two requests ask for the same fence. What became of them does not count, and neither does a compiled profile.
impl PartialEq for FenceRequest {
    fn eq(&self, other: &Self) -> bool {
        self.launcher == other.launcher && self.policy == other.policy
    }
}

impl Eq for FenceRequest {}

#[cfg(all(test, unix))]
#[path = "request_tests.rs"]
mod tests;
