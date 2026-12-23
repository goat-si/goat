//! Starting an agent through the Vault fence launcher ([goat2_engine_api::vault_fence]).
//!
//! The launcher becomes the agent, so it is spawned exactly as the agent would be: same folder, environment,
//! process group, priority and stderr. Only its first exchange over standard input and output is not the agent's.

use std::io;

use goat2_engine_api::vault_fence::{FenceOutcome, FenceRequest};
#[cfg(unix)]
use goat2_engine_api::vault_fence::{
    FENCE_START_TIMEOUT, FenceAnswer, FenceStartError, LAUNCHER_MISSING,
};

use super::{ChildProcess, Launch};

/// A spawned process. With a fence request it is the launcher, which still has to answer.
pub(crate) struct Starting {
    child: ChildProcess,
    #[cfg_attr(not(unix), allow(dead_code))]
    launch: Launch,
    /// The request the launcher has not answered yet.
    #[cfg_attr(not(unix), allow(dead_code))]
    unanswered: Option<FenceRequest>,
}

/// What a launcher's answer leads to.
pub(crate) enum Confirmed {
    /// The agent runs, and its standard input and output are untouched.
    Running(ChildProcess),
    /// The launcher refused and is gone. The agent may start once without the fence.
    #[cfg_attr(not(unix), allow(dead_code))]
    Plain(PlainStart),
}

/// The one start without the fence that a refusal allows.
pub(crate) struct PlainStart(Launch);

impl PlainStart {
    pub(crate) fn spawn(self) -> io::Result<ChildProcess> {
        ChildProcess::spawn_program(&self.0, None)
    }
}

impl ChildProcess {
    /// Start the agent, behind the fence if the launch asks for one, and wait until it is certain that it runs.
    /// At most one agent process comes out of this. A failure of the fence is a
    /// [goat2_engine_api::vault_fence::FenceStartError] inside the error.
    pub async fn start(launch: &Launch) -> io::Result<Self> {
        match Self::begin(launch)?.confirm().await? {
            Confirmed::Running(child) => Ok(child),
            Confirmed::Plain(plain) => plain.spawn(),
        }
    }

    /// The first half of [Self::start], for a caller that may not wait at this point. It spawns one process.
    pub(crate) fn begin(launch: &Launch) -> io::Result<Starting> {
        let Some(request) = &launch.fence else {
            return Starting::running(launch);
        };
        Self::begin_fenced(launch, request)
    }

    #[cfg(not(unix))]
    fn begin_fenced(launch: &Launch, request: &FenceRequest) -> io::Result<Starting> {
        // There is no launcher here, whatever the request allows.
        let _ = request.record(FenceOutcome::Unavailable {
            code: goat2_engine_api::vault_fence::UNSUPPORTED.to_owned(),
        });
        Starting::running(launch)
    }

    #[cfg(unix)]
    fn begin_fenced(launch: &Launch, request: &FenceRequest) -> io::Result<Starting> {
        // Behind the launcher a missing folder or program would look like a launcher failure.
        launch.check_startable()?;
        if !request.launcher().is_absolute() {
            return Err(FenceStartError::LauncherFailed(io::ErrorKind::InvalidInput).into());
        }
        let spawned = if request.launcher_is_missing() {
            None
        } else {
            match Self::spawn_program(launch, Some(request.launcher())) {
                Ok(child) => Some(child),
                Err(_) if request.launcher_is_missing() => None,
                Err(error) => return Err(FenceStartError::LauncherFailed(error.kind()).into()),
            }
        };
        match spawned {
            Some(child) => Ok(Starting {
                child,
                launch: launch.clone(),
                unanswered: Some(request.clone()),
            }),
            None => {
                request.admit_plain_start(LAUNCHER_MISSING)?;
                Starting::running(launch)
            }
        }
    }
}

impl Starting {
    /// Started without a launcher, so there is nothing to wait for.
    fn running(launch: &Launch) -> io::Result<Self> {
        Ok(Self {
            child: ChildProcess::spawn_program(launch, None)?,
            launch: launch.clone(),
            unanswered: None,
        })
    }

    /// Wait for the launcher's answer. Every failure ends the process group first. Dropping this future kills it.
    #[cfg(unix)]
    pub(crate) async fn confirm(self) -> io::Result<Confirmed> {
        let Self {
            mut child,
            launch,
            unanswered,
        } = self;
        let Some(request) = unanswered else {
            return Ok(Confirmed::Running(child));
        };
        let answer = tokio::time::timeout(FENCE_START_TIMEOUT, child.answer(&request))
            .await
            .unwrap_or(Err(FenceStartError::TimedOut));
        let failure = match answer {
            Ok(FenceAnswer::Started) => {
                if request.record(FenceOutcome::Enforced) {
                    child.place_for_memory_limit(&launch);
                    return Ok(Confirmed::Running(child));
                }
                FenceStartError::Lost
            }
            Ok(FenceAnswer::Refused { code }) => match request.admit_plain_start(&code) {
                Ok(()) => {
                    child.forget_refused_launcher();
                    return Ok(Confirmed::Plain(PlainStart(launch)));
                }
                Err(error) => error,
            },
            Err(error) => error,
        };
        child.kill_group();
        child.terminate_group().await;
        Err(failure.into())
    }

    #[cfg(not(unix))]
    pub(crate) async fn confirm(self) -> io::Result<Confirmed> {
        Ok(Confirmed::Running(self.child))
    }
}

#[cfg(unix)]
impl ChildProcess {
    /// The launcher's answer. A refusal counts only once the launcher has exited and left nothing behind.
    async fn answer(&mut self, request: &FenceRequest) -> Result<FenceAnswer, FenceStartError> {
        let (Some(stdin), Some(stdout)) = (self.stdin.as_mut(), self.stdout.as_mut()) else {
            return Err(FenceStartError::Closed);
        };
        let answer = request.confirm(stdin, stdout).await?;
        if matches!(answer, FenceAnswer::Refused { .. }) {
            self.stdin.take();
            if self.wait().await.is_none() || self.group_alive() {
                return Err(FenceStartError::UnexpectedAnswer);
            }
        }
        Ok(answer)
    }

    /// The launcher ran in the agent's place until now. A refused one never needs a limit.
    fn place_for_memory_limit(&mut self, launch: &Launch) {
        self.memory_placement =
            goat2_engine_api::agent_memory_limit::place(self.pid, &launch.memory_limit);
    }

    /// The agent started next carries the same marker, so this one must not sweep it or remove its record.
    fn forget_refused_launcher(mut self) {
        self.launch_record = None;
    }
}
