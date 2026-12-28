//! Ends one pooled server. A server is asked to stop twice, with at most [`super::StdioPoolConfig::shutdown_grace`] to
//! react each time, and is then killed together with every helper it started.

use std::future::Future;
#[cfg(unix)]
use std::io;
use std::time::Duration;

use goat2_engine_api::owned_groups::{OwnedGroup, register_child};
use goat2_engine_api::process::GroupGuard;
use goat2_engine_api::spawn_guard::{ProcessTree, spawn_locked};
use tokio::process::{Child, Command};
use tokio::sync::watch;

/// How often a server is asked to stop before it is killed. Closing stdin is the only request Windows has, and it
/// cannot be repeated.
pub(super) const SHUTDOWN_CYCLES: u32 = if cfg!(unix) { 2 } else { 1 };
/// How long to wait for killed processes. Only one stuck in the kernel takes longer, and it must not hang the host.
const KILLED_TIMEOUT: Duration = Duration::from_secs(2);
/// Nothing reports the end of a process that is not our child, so the group is looked at this often.
const GROUP_POLL: Duration = Duration::from_millis(20);

/// Asks for the end of one server and waits for it. The pool keeps one for every server that is starting, running or
/// being stopped.
#[derive(Clone)]
pub(super) struct StopHandle {
    reason: watch::Sender<Option<String>>,
    ended: watch::Receiver<()>,
}

/// The other side, held by the task that owns the server. Dropping it reports the server as ended.
pub(super) struct StopRequests {
    reason: watch::Receiver<Option<String>>,
    _ended: watch::Sender<()>,
}

pub(super) fn stop_channel() -> (StopHandle, StopRequests) {
    let (reason_tx, reason_rx) = watch::channel(None);
    let (ended_tx, ended_rx) = watch::channel(());
    (
        StopHandle {
            reason: reason_tx,
            ended: ended_rx,
        },
        StopRequests {
            reason: reason_rx,
            _ended: ended_tx,
        },
    )
}

impl StopHandle {
    /// Never waits. The first reason stays.
    pub(super) fn request(&self, reason: &str) {
        self.reason.send_if_modified(|current| {
            let first = current.is_none();
            if first {
                *current = Some(reason.to_owned());
            }
            first
        });
    }

    /// Returns once the server and its helpers have ended. Giving up the wait does not stop the teardown.
    pub(super) async fn ended(&self) {
        let mut ended = self.ended.clone();
        while ended.changed().await.is_ok() {}
    }
}

impl StopRequests {
    pub(super) async fn requested(&mut self) -> String {
        match self.reason.wait_for(Option::is_some).await {
            Ok(reason) => reason.clone().unwrap_or_default(),
            Err(_) => "the pool is gone".to_owned(),
        }
    }
}

/// A server and everything it started: its process group on Unix, its job on Windows. Dropping it, as a dropped runtime
/// does, kills them all without asking first and leaves the reaping to tokio.
pub(super) struct ServerProcess {
    // Dropped first, while the child still holds the group's id.
    group: GroupGuard,
    tree: ProcessTree,
    pub(super) child: Child,
    recorded: Option<OwnedGroup>,
}

impl ServerProcess {
    /// The error is safe to show: it never holds the command or its arguments.
    pub(super) fn start(command: &mut Command) -> Result<Self, String> {
        #[cfg(unix)]
        command.process_group(0);
        let (child, tree) = ProcessTree::spawn(command, |command| spawn_locked(|| command.spawn()))
            .map_err(|error| error.kind().to_string())?;
        let mut process = Self {
            group: GroupGuard::new(child.id()),
            tree,
            child,
            recorded: None,
        };
        // In its own group the server no longer ends with the host, so host.json has to know it.
        process.recorded = register_child(&process.child).map_err(|error| error.to_string())?;
        Ok(process)
    }

    /// Returns once the server itself has exited; its helpers may still run.
    pub(super) async fn exited(&mut self) {
        let _ = self.child.wait().await;
    }

    /// Returns once the server is reaped and its helpers have ended. The caller sends no signal after that, because the
    /// id of an empty group can be given to someone else. A helper that nobody reaps counts as running, so in a
    /// container whose first process does not reap, stopping takes as long as for a server that ignores the requests.
    async fn ended(&mut self) {
        self.exited().await;
        while self.has_members() {
            tokio::time::sleep(GROUP_POLL).await;
        }
    }

    #[cfg(unix)]
    fn has_members(&self) -> bool {
        // EPERM: there are members that may not be signalled; on macOS also when only zombies are left.
        match signal_group(self.group.pgid, 0) {
            Ok(()) => true,
            Err(error) => error.raw_os_error() == Some(libc::EPERM),
        }
    }

    #[cfg(not(unix))]
    fn has_members(&self) -> bool {
        self.tree.alive() == Some(true)
    }

    /// Ends the server, whose stdin the caller has closed, and returns whether it had to be killed.
    pub(super) async fn stop(mut self, grace: Duration) -> bool {
        #[cfg(unix)]
        let request = {
            let group = self.group.pgid;
            move || {
                let _ = signal_group(group, libc::SIGTERM);
            }
        };
        #[cfg(not(unix))]
        let request = || {};
        let killed = !stop_in_cycles(grace, request, self.ended()).await;
        if killed {
            self.group.kill();
            self.tree.terminate();
            let _ = self.child.start_kill();
            if tokio::time::timeout(KILLED_TIMEOUT, self.ended())
                .await
                .is_err()
            {
                tracing::warn!("a killed stdio MCP server has not finished exiting");
            }
        }
        self.group.disarm();
        killed
    }
}

#[cfg(unix)]
fn signal_group(group: Option<u32>, signal: libc::c_int) -> io::Result<()> {
    let group = group
        .and_then(|group| libc::pid_t::try_from(group).ok())
        .filter(|group| *group > 1)
        .ok_or_else(|| io::Error::from_raw_os_error(libc::ESRCH))?;
    // SAFETY: a plain signal to the group that our own child leads.
    if unsafe { libc::kill(-group, signal) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Asks up to [SHUTDOWN_CYCLES] times and waits at most `grace` after each for `ended`. False: it never ended.
pub(super) async fn stop_in_cycles(
    grace: Duration,
    mut request: impl FnMut(),
    ended: impl Future<Output = ()>,
) -> bool {
    tokio::pin!(ended);
    for _ in 0..SHUTDOWN_CYCLES {
        request();
        if tokio::time::timeout(grace, ended.as_mut()).await.is_ok() {
            return true;
        }
    }
    false
}
