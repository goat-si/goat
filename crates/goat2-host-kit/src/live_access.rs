//! The remote live access fence (owner 2026-12-09): the current [RemoteLiveAccess] of this host plus
//! one generation per surface, bumped whenever that surface is lowered (control to view, anything to
//! off). A remote live view, takeover or input is admitted against the current mode and gets a
//! [LiveAccessTicket]; work admitted earlier checks its ticket again right before it acts, so nothing
//! admitted before an opt-out runs after it. The settings store owns the fence and moves it before it
//! publishes new settings.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use goat2_contracts::{LiveAccessMode, LiveAccessSurface, RemoteLiveAccess};
use tokio::sync::watch;

/// The fence state: modes and per-surface lowering generations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveAccessState {
    pub access: RemoteLiveAccess,
    /// Indexed by [surface_index].
    pub generations: [u64; 3],
}

impl LiveAccessState {
    pub fn mode(&self, surface: LiveAccessSurface) -> LiveAccessMode {
        self.access.mode(surface)
    }

    pub fn generation(&self, surface: LiveAccessSurface) -> u64 {
        self.generations[surface_index(surface)]
    }
}

/// Position of a surface in [LiveAccessState::generations].
pub fn surface_index(surface: LiveAccessSurface) -> usize {
    match surface {
        LiveAccessSurface::Devices => 0,
        LiveAccessSurface::Desktop => 1,
        LiveAccessSurface::Browser => 2,
    }
}

/// Why a remote live request was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveAccessDenied {
    pub surface: LiveAccessSurface,
    pub mode: LiveAccessMode,
    /// The surface was lowered after the request was admitted (and may have been raised again).
    pub revoked: bool,
}

impl LiveAccessDenied {
    /// Wire reason: `live_access_off` or `live_access_view_only`.
    pub fn reason(&self) -> &'static str {
        if self.revoked {
            return "live_access_revoked";
        }
        match self.mode {
            LiveAccessMode::Off => "live_access_off",
            _ => "live_access_view_only",
        }
    }

    /// A person-readable refusal naming the surface.
    pub fn message(&self) -> String {
        if self.revoked {
            return "Live access on this machine changed; open the live view again.".to_owned();
        }
        let what = match self.surface {
            LiveAccessSurface::Devices => "devices",
            LiveAccessSurface::Desktop => "the desktop",
            LiveAccessSurface::Browser => "browser tabs",
        };
        match self.mode {
            LiveAccessMode::Off => {
                format!("This machine does not share live access to {what} with other devices.")
            }
            _ => format!("This machine lets other devices watch {what} but not control them."),
        }
    }
}

type Listener = Arc<dyn Fn(LiveAccessSurface) + Send + Sync>;

tokio::task_local! {
    /// The ticket of the remote request the current task runs for (a peer's device picture or
    /// input). Code deeper in the same task checks it right before it acts ([scoped_ticket]).
    pub static REMOTE_LIVE_TICKET: LiveAccessTicket;
}

/// The [REMOTE_LIVE_TICKET] of the current task, if a remote request set one.
pub fn scoped_ticket() -> Option<LiveAccessTicket> {
    REMOTE_LIVE_TICKET.try_with(Clone::clone).ok()
}

/// The shared fence (cheap to clone).
#[derive(Clone)]
pub struct LiveAccessFence {
    state: Arc<watch::Sender<LiveAccessState>>,
    listeners: Arc<Mutex<Vec<(u64, Listener)>>>,
    next_listener: Arc<AtomicU64>,
}

/// Keeps one [LiveAccessFence::on_lowered] callback registered; dropping it removes the callback.
pub struct LiveAccessListener {
    listeners: std::sync::Weak<Mutex<Vec<(u64, Listener)>>>,
    id: u64,
}

impl Drop for LiveAccessListener {
    fn drop(&mut self) {
        if let Some(listeners) = self.listeners.upgrade() {
            listeners
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .retain(|(id, _)| *id != self.id);
        }
    }
}

impl std::fmt::Debug for LiveAccessFence {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveAccessFence")
            .field("state", &*self.state.borrow())
            .finish()
    }
}

impl LiveAccessFence {
    pub fn new(access: RemoteLiveAccess) -> Self {
        Self {
            state: Arc::new(
                watch::channel(LiveAccessState {
                    access,
                    generations: [0; 3],
                })
                .0,
            ),
            listeners: Arc::new(Mutex::new(Vec::new())),
            next_listener: Arc::new(AtomicU64::new(1)),
        }
    }

    /// Runs `callback` synchronously for every surface a later [Self::set] lowers, before `set`
    /// returns (so before the settings store publishes). Callbacks must only flip flags: they run
    /// under the settings write.
    pub fn on_lowered(
        &self,
        callback: impl Fn(LiveAccessSurface) + Send + Sync + 'static,
    ) -> LiveAccessListener {
        let id = self.next_listener.fetch_add(1, Ordering::Relaxed);
        self.listeners
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push((id, Arc::new(callback)));
        LiveAccessListener {
            listeners: Arc::downgrade(&self.listeners),
            id,
        }
    }

    /// The current state.
    pub fn state(&self) -> LiveAccessState {
        *self.state.borrow()
    }

    /// The current state and every change (a raise or a lowering).
    pub fn subscribe(&self) -> watch::Receiver<LiveAccessState> {
        self.state.subscribe()
    }

    /// Moves the fence to `next`: each lowered surface gets a new generation, which invalidates every
    /// ticket admitted for it. Returns the surfaces that were lowered.
    pub fn set(&self, next: RemoteLiveAccess) -> Vec<LiveAccessSurface> {
        let mut lowered = Vec::new();
        self.state.send_if_modified(|state| {
            if state.access == next {
                return false;
            }
            for surface in LiveAccessSurface::ALL {
                if state.access.lowered(&next, surface) {
                    state.generations[surface_index(surface)] += 1;
                    lowered.push(surface);
                }
            }
            state.access = next;
            true
        });
        if !lowered.is_empty() {
            let listeners: Vec<Listener> = self
                .listeners
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .iter()
                .map(|(_, listener)| listener.clone())
                .collect();
            for surface in &lowered {
                for listener in &listeners {
                    listener(*surface);
                }
            }
        }
        lowered
    }

    /// Admits one remote request that needs `need` on `surface`.
    pub fn admit(
        &self,
        surface: LiveAccessSurface,
        need: LiveAccessMode,
    ) -> Result<LiveAccessTicket, LiveAccessDenied> {
        let state = self.state();
        let mode = state.mode(surface);
        if mode < need || need == LiveAccessMode::Off {
            return Err(LiveAccessDenied {
                surface,
                mode,
                revoked: false,
            });
        }
        Ok(LiveAccessTicket {
            fence: self.clone(),
            surface,
            need,
            generation: state.generation(surface),
        })
    }
}

/// One admitted remote live request. Valid while its surface was not lowered since admission.
#[derive(Clone)]
pub struct LiveAccessTicket {
    fence: LiveAccessFence,
    surface: LiveAccessSurface,
    need: LiveAccessMode,
    generation: u64,
}

impl std::fmt::Debug for LiveAccessTicket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveAccessTicket")
            .field("surface", &self.surface)
            .field("need", &self.need)
            .field("generation", &self.generation)
            .finish()
    }
}

impl LiveAccessTicket {
    pub fn surface(&self) -> LiveAccessSurface {
        self.surface
    }

    /// Ok while the surface was not lowered since admission and still allows what was admitted;
    /// otherwise the refusal to answer with.
    pub fn check(&self) -> Result<(), LiveAccessDenied> {
        let state = self.fence.state();
        let mode = state.mode(self.surface);
        if mode < self.need {
            return Err(LiveAccessDenied {
                surface: self.surface,
                mode,
                revoked: false,
            });
        }
        if state.generation(self.surface) != self.generation {
            return Err(LiveAccessDenied {
                surface: self.surface,
                mode,
                revoked: true,
            });
        }
        Ok(())
    }

    pub fn is_valid(&self) -> bool {
        self.check().is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(surface: LiveAccessSurface, mode: LiveAccessMode) -> RemoteLiveAccess {
        let mut access = RemoteLiveAccess::default();
        match surface {
            LiveAccessSurface::Devices => access.devices = mode,
            LiveAccessSurface::Desktop => access.desktop = mode,
            LiveAccessSurface::Browser => access.browser = mode,
        }
        access
    }

    #[test]
    fn listeners_run_for_each_lowered_surface_until_dropped() {
        let fence = LiveAccessFence::new(RemoteLiveAccess::default());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = seen.clone();
        let listener = fence.on_lowered(move |surface| sink.lock().unwrap().push(surface));
        fence.set(with(LiveAccessSurface::Browser, LiveAccessMode::Off));
        fence.set(RemoteLiveAccess::default());
        assert_eq!(*seen.lock().unwrap(), vec![LiveAccessSurface::Browser]);
        drop(listener);
        fence.set(with(LiveAccessSurface::Desktop, LiveAccessMode::View));
        assert_eq!(*seen.lock().unwrap(), vec![LiveAccessSurface::Browser]);
    }

    #[tokio::test]
    async fn scoped_ticket_is_seen_inside_the_scope_only() {
        let fence = LiveAccessFence::new(RemoteLiveAccess::default());
        let ticket = fence
            .admit(LiveAccessSurface::Devices, LiveAccessMode::Control)
            .unwrap();
        assert!(scoped_ticket().is_none());
        let inner = REMOTE_LIVE_TICKET
            .scope(ticket, async { scoped_ticket().map(|t| t.surface()) })
            .await;
        assert_eq!(inner, Some(LiveAccessSurface::Devices));
    }

    #[test]
    fn default_admits_view_and_control_on_every_surface() {
        let fence = LiveAccessFence::new(RemoteLiveAccess::default());
        for surface in LiveAccessSurface::ALL {
            assert!(fence.admit(surface, LiveAccessMode::View).is_ok());
            assert!(fence.admit(surface, LiveAccessMode::Control).is_ok());
        }
    }

    #[test]
    fn view_refuses_control_and_off_refuses_everything() {
        let fence = LiveAccessFence::new(with(LiveAccessSurface::Desktop, LiveAccessMode::View));
        assert!(
            fence
                .admit(LiveAccessSurface::Desktop, LiveAccessMode::View)
                .is_ok()
        );
        let denied = fence
            .admit(LiveAccessSurface::Desktop, LiveAccessMode::Control)
            .unwrap_err();
        assert_eq!(denied.reason(), "live_access_view_only");
        fence.set(with(LiveAccessSurface::Desktop, LiveAccessMode::Off));
        let denied = fence
            .admit(LiveAccessSurface::Desktop, LiveAccessMode::View)
            .unwrap_err();
        assert_eq!(denied.reason(), "live_access_off");
        assert!(
            fence
                .admit(LiveAccessSurface::Browser, LiveAccessMode::Control)
                .is_ok()
        );
    }

    #[test]
    fn lowering_invalidates_only_that_surfaces_tickets_and_a_raise_does_not_revive_them() {
        let fence = LiveAccessFence::new(RemoteLiveAccess::default());
        let desktop = fence
            .admit(LiveAccessSurface::Desktop, LiveAccessMode::Control)
            .unwrap();
        let browser = fence
            .admit(LiveAccessSurface::Browser, LiveAccessMode::Control)
            .unwrap();
        let lowered = fence.set(with(LiveAccessSurface::Desktop, LiveAccessMode::View));
        assert_eq!(lowered, vec![LiveAccessSurface::Desktop]);
        assert_eq!(
            desktop.check().unwrap_err().reason(),
            "live_access_view_only"
        );
        assert!(browser.is_valid());
        // Raised back: the old ticket stays dead (the generation moved); a new one is admitted.
        assert!(fence.set(RemoteLiveAccess::default()).is_empty());
        assert_eq!(desktop.check().unwrap_err().reason(), "live_access_revoked");
        assert!(
            fence
                .admit(LiveAccessSurface::Desktop, LiveAccessMode::Control)
                .unwrap()
                .is_valid()
        );
    }

    #[test]
    fn any_lowering_invalidates_earlier_tickets_of_the_surface() {
        let fence = LiveAccessFence::new(RemoteLiveAccess::default());
        let view = fence
            .admit(LiveAccessSurface::Browser, LiveAccessMode::View)
            .unwrap();
        fence.set(with(LiveAccessSurface::Browser, LiveAccessMode::View));
        // Control to view moved the generation: every earlier ticket of the surface is refused, the
        // stream that holds one re-admits (the panel stream keeps view subscriptions by re-admitting).
        assert_eq!(view.check().unwrap_err().reason(), "live_access_revoked");
        let view = fence
            .admit(LiveAccessSurface::Browser, LiveAccessMode::View)
            .unwrap();
        fence.set(with(LiveAccessSurface::Browser, LiveAccessMode::Off));
        assert_eq!(view.check().unwrap_err().reason(), "live_access_off");
    }
}
