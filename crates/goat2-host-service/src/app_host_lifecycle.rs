//! Ownership transitions shared by the running host's lifecycle routes and its stdin watcher.
use crate::config::HostOwner;
use crate::host_process::HostJsonSnapshots;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Shared between the routes and `main` (stdin watcher, stop).
/// Who may end this host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ownership {
    /// The app that started it may stop it.
    Owned,
    // The old UI no longer owns stdin. A verified successor may still retire this host when idle.
    ReleasedForUpdate,
    /// Kept running without the app: only an explicit stop ends it, from the CLI or from the app that proves it started
    /// this host (`ownerId` stays in `host.json`).
    Detached,
    /// A stop was accepted.
    Stopping,
}

pub struct Lifecycle {
    state: std::sync::Mutex<Ownership>,
    /// Detached at some point (also while stopping): stdin EOF no longer ends the host.
    detached: AtomicBool,
    stop: tokio::sync::Notify,
    stop_requested: AtomicBool,
    snapshots: Arc<HostJsonSnapshots>,
}

/// Why a lifecycle change was refused.
#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    Detached,
    Stopping,
    /// Work is running (this many threads).
    Busy(usize),
    Failed(String),
}

impl Lifecycle {
    pub fn new(snapshots: Arc<HostJsonSnapshots>, owner: HostOwner) -> Arc<Self> {
        let service = owner == HostOwner::Service;
        Arc::new(Self {
            state: std::sync::Mutex::new(if service {
                Ownership::Detached
            } else {
                Ownership::Owned
            }),
            detached: AtomicBool::new(service),
            stop: tokio::sync::Notify::new(),
            stop_requested: AtomicBool::new(false),
            snapshots,
        })
    }

    /// True once nothing should end this host when its parent goes (service, or detached).
    pub fn detached(&self) -> bool {
        self.detached.load(Ordering::SeqCst)
    }

    /// True as soon as a stop has been accepted, even while shutdown is still in progress.
    pub fn stopping(&self) -> bool {
        *self.state.lock().unwrap_or_else(|p| p.into_inner()) == Ownership::Stopping
    }

    /// Keep running without the app: ignore stdin EOF, record `owner: service`. Refused once a
    /// stop was accepted.
    pub fn detach(&self) -> Result<(), Refused> {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        match *state {
            Ownership::Stopping => Err(Refused::Stopping),
            Ownership::Detached => Ok(()),
            Ownership::Owned | Ownership::ReleasedForUpdate => {
                self.snapshots
                    .set_owner(HostOwner::Service)
                    .map_err(Refused::Failed)?;
                self.detached.store(true, Ordering::SeqCst);
                *state = Ownership::Detached;
                Ok(())
            }
        }
    }

    /// The transitioning UI gives up its parent/EOF claim, but this remains an app-managed host.
    /// A fresh instance check binds this handoff to the server identified before the bundle swap.
    pub fn release_for_update(&self, instance: &str) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if !matches!(*state, Ownership::Owned | Ownership::ReleasedForUpdate)
            || !self.snapshots.matches_instance(instance)
        {
            return false;
        }
        *state = Ownership::ReleasedForUpdate;
        true
    }

    /// Require proof of the exact server start and of a forward replacement before the stop fence.
    /// Older UI binaries omit the headers and therefore cannot retire a newer server.
    pub fn accepts_replacement(&self, instance: &str, target: &str) -> bool {
        self.snapshots.matches_instance(instance)
            && crate::update::release_source::can_replace_running_host(
                &goat2_host_kit::build_info::version(),
                target,
            )
    }

    /// The app ending the host it started (its stop request, or its stdin closing): refused once
    /// the host was ever detached, also after an explicit stop began.
    pub fn stop_if_owned(&self) -> Result<(), Refused> {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if self.detached.load(Ordering::SeqCst)
            || matches!(*state, Ownership::Detached | Ownership::ReleasedForUpdate)
        {
            return Err(Refused::Detached);
        }
        *state = Ownership::Stopping;
        drop(state);
        self.notify_stop();
        Ok(())
    }

    /// An explicit stop (`goat2-host stop`, a person): accepted in every state.
    pub fn request_stop(&self) {
        *self.state.lock().unwrap_or_else(|p| p.into_inner()) = Ownership::Stopping;
        self.notify_stop();
    }

    /// The app that proved it started this host replacing it (Restart GOAT host): accepted only
    /// while the host is app-owned and `busy` reports no running work, decided under the lock
    /// that also decides a detach. A run that starts after this is fenced by shutdown.
    pub fn stop_if_owned_and_idle(&self, busy: impl FnOnce() -> usize) -> Result<(), Refused> {
        self.stop_idle(false, busy)
    }

    /// An explicit stop that never interrupts work (`goat2 host restart`, #7237): accepted from every owner,
    /// decided under the same lock.
    pub fn stop_if_idle(&self, busy: impl FnOnce() -> usize) -> Result<(), Refused> {
        self.stop_idle(true, busy)
    }

    /// Whether `instance` names this start of the host.
    pub fn is_instance(&self, instance: &str) -> bool {
        self.snapshots.matches_instance(instance)
    }

    fn stop_idle(&self, any_owner: bool, busy: impl FnOnce() -> usize) -> Result<(), Refused> {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let detached = self.detached.load(Ordering::SeqCst) || *state == Ownership::Detached;
        if detached && !any_owner {
            return Err(Refused::Detached);
        }
        if *state == Ownership::Stopping {
            return Err(Refused::Stopping);
        }
        let running = busy();
        if running > 0 {
            return Err(Refused::Busy(running));
        }
        *state = Ownership::Stopping;
        drop(state);
        self.notify_stop();
        Ok(())
    }

    fn notify_stop(&self) {
        self.stop_requested.store(true, Ordering::SeqCst);
        self.stop.notify_waiters();
    }

    /// Resolves when a stop was requested (also if it was requested before the call).
    pub async fn stopped(&self) {
        loop {
            let notified = self.stop.notified();
            if self.stop_requested.load(Ordering::SeqCst) {
                return;
            }
            notified.await;
        }
    }
}

/// SIGINT and SIGTERM: an explicit stop, marked under the lifecycle lock before `stop` hears of
/// it, so a detach from then on is refused (409) instead of answered 200 by a host that is ending.
/// The SIGTERM handler is installed before this returns. Call inside the Tokio runtime.
pub fn stop_on_signals(
    lifecycle: Arc<Lifecycle>,
    stop: tokio::sync::mpsc::UnboundedSender<&'static str>,
) {
    // Both handlers are installed before this returns (a signal right after start is a stop,
    // never the default termination that would leave engine groups running).
    #[cfg(unix)]
    if let Ok(mut interrupt) =
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())
    {
        let lifecycle = lifecycle.clone();
        let stop = stop.clone();
        tokio::spawn(async move {
            if interrupt.recv().await.is_some() {
                lifecycle.request_stop();
                let _ = stop.send("interrupt");
            }
        });
    }
    #[cfg(not(unix))]
    if let Ok(mut interrupt) = tokio::signal::windows::ctrl_c() {
        let lifecycle = lifecycle.clone();
        let stop = stop.clone();
        tokio::spawn(async move {
            if interrupt.recv().await.is_some() {
                lifecycle.request_stop();
                let _ = stop.send("interrupt");
            }
        });
    }
    #[cfg(unix)]
    if let Ok(mut term) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
    {
        tokio::spawn(async move {
            if term.recv().await.is_some() {
                lifecycle.request_stop();
                let _ = stop.send("terminate");
            }
        });
    }
    #[cfg(not(unix))]
    let _ = (lifecycle, stop);
}
