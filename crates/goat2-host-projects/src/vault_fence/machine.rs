//! Whether this machine can put up the fence.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use goat2_engine_api::vault_fence::{FenceFailure, FenceStartError};
use goat2_sandbox::FenceUnavailable;

/// Asks a launcher. In the product this is [goat2_engine_api::vault_fence::probe_machine].
pub type Probe = Arc<dyn Fn(&Path) -> Result<(), FenceStartError> + Send + Sync>;

/// What is known about this machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum MachineFence {
    /// Agents start behind the fence. Without `full` the kernel leaves a gap, and no session counts as enforced.
    Ready { launcher: PathBuf, full: bool },
    /// This machine cannot, whatever the files on it look like. Agents start as they do without the setting.
    Cannot(FenceUnavailable),
    /// Nobody knows. Nothing starts that needs the fence.
    Unknown(FenceStartError),
}

pub(super) struct Machine {
    host_program: Option<PathBuf>,
    probe: Probe,
    answer: Mutex<Option<MachineFence>>,
    /// How often the launcher was asked.
    asked: AtomicU64,
}

impl Machine {
    /// Only the launcher beside `host_program` is ever asked.
    pub(super) fn new(host_program: Option<PathBuf>, probe: Probe) -> Self {
        Self {
            host_program,
            probe,
            answer: Mutex::default(),
            asked: AtomicU64::new(0),
        }
    }

    /// For a start. An unknown answer is asked for again.
    pub(super) fn answer(&self) -> MachineFence {
        self.answer_after(self.ticket())
    }

    /// The last answer, for questions that start nothing. Asks only when nobody did.
    pub(super) fn last(&self) -> MachineFence {
        self.answer_after(0)
    }

    /// The last answer, when there is one and nobody is asking now.
    pub(super) fn known(&self) -> Option<MachineFence> {
        self.answer.try_lock().ok()?.clone()
    }

    /// How often the launcher had been asked when a start began to wait.
    pub(super) fn ticket(&self) -> u64 {
        self.asked.load(Ordering::SeqCst)
    }

    /// The lock is held while the launcher is asked. Whoever waited for it takes that answer, also an unknown one, so many
    /// starts do not ask one after the other.
    pub(super) fn answer_after(&self, ticket: u64) -> MachineFence {
        let mut answer = self.answer.lock().unwrap_or_else(PoisonError::into_inner);
        match &*answer {
            Some(known @ (MachineFence::Ready { .. } | MachineFence::Cannot(_))) => known.clone(),
            Some(unknown) if self.ticket() > ticket => unknown.clone(),
            _ => {
                let asked = self.ask();
                self.asked.fetch_add(1, Ordering::SeqCst);
                answer.insert(asked).clone()
            }
        }
    }

    fn ask(&self) -> MachineFence {
        if !cfg!(unix) {
            return MachineFence::Cannot(FenceUnavailable::SystemUnsupported);
        }
        let beside = (self.host_program.as_deref()).map(crate::sandbox::look_beside_host);
        let launcher = match beside.transpose() {
            Ok(found) => found.flatten(),
            // An agent can cause this, and must not get a machine without a fence that way.
            Err(error) => {
                let refused = FenceStartError::refused("installation_unusable", error.to_string());
                return MachineFence::Unknown(refused);
            }
        };
        let Some(launcher) = launcher else {
            return MachineFence::Cannot(FenceUnavailable::LauncherMissing);
        };
        let Err(error) = (self.probe)(&launcher) else {
            return MachineFence::Ready {
                launcher,
                full: true,
            };
        };
        match reason_of(&error) {
            Some(FenceUnavailable::AbstractSocketsReachable) => MachineFence::Ready {
                launcher,
                full: false,
            },
            Some(reason) if reason.allows_unfenced_start() => MachineFence::Cannot(reason),
            _ => MachineFence::Unknown(error),
        }
    }
}

/// The reason the launcher gave. Only its own words count, not a failure to start it or to hear from it.
fn reason_of(error: &FenceStartError) -> Option<FenceUnavailable> {
    match &error.failure {
        FenceFailure::Refused { code } => reason_named(code),
        _ => None,
    }
}

/// None for a code this build does not know.
pub(super) fn reason_named(code: &str) -> Option<FenceUnavailable> {
    FenceUnavailable::from_status(&format!("fence:{code}"))
}
