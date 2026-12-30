//! Remote-viewer pause gate, session publication, and remote-control cut handling.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use goat2_contracts::screen_relay::ScreenRelayTabId;
use goat2_contracts::{LiveViewRemoteSession, LiveViewRemoteState, PreviewFrameSurface};
use tokio::sync::watch;

use super::revoke::queue_pending_release;
use super::{ControlLease, LiveControlTable, TabControlKey};
use crate::screen::live_frames::BrowserLiveFramesHub;

impl LiveControlTable {
    /// Remote viewers' sessions and the pause flag right now.
    pub(crate) fn remote_state(&self) -> LiveViewRemoteState {
        self.remote_state.borrow().clone()
    }

    /// Follows [Self::remote_state]; each change is published once.
    pub(crate) fn subscribe_remote(&self) -> watch::Receiver<LiveViewRemoteState> {
        self.remote_state.subscribe()
    }

    /// Whether remote viewers' input and takeovers are refused right now.
    pub(crate) fn remote_paused(&self) -> bool {
        self.remote_paused.load(Ordering::SeqCst)
    }

    /// Pauses or resumes remote viewers' control. Pausing with no remote lease changes nothing. A
    /// pause returns once every remote take, input or navigation that passed the check before it has
    /// finished, so nothing a remote viewer sent lands after the person saw "paused".
    pub(crate) async fn set_remote_paused(&self, paused: bool) -> LiveViewRemoteState {
        let epoch = {
            let leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
            let epoch = self.remote_pause_epoch.fetch_add(1, Ordering::SeqCst) + 1;
            if paused {
                // Refuse new remote operations now; announce the pause once it is in force.
                self.remote_paused.store(true, Ordering::SeqCst);
            } else {
                self.clear_remote_pause_locked();
            }
            self.publish_remote_locked(&leases);
            epoch
        };
        if paused {
            drop(self.remote_gate.write().await);
            let leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
            if self.remote_paused.load(Ordering::SeqCst)
                && self.remote_pause_epoch.load(Ordering::SeqCst) == epoch
            {
                self.remote_pause_confirmed.store(true, Ordering::SeqCst);
                self.publish_remote_locked(&leases);
            }
        }
        self.remote_state()
    }

    /// Ends any pause (resume, cut, or no remote lease left). Call with `leases` held.
    fn clear_remote_pause_locked(&self) {
        self.remote_paused.store(false, Ordering::SeqCst);
        self.remote_pause_confirmed.store(false, Ordering::SeqCst);
        self.remote_pause_epoch.fetch_add(1, Ordering::SeqCst);
    }

    /// Held by a remote viewer's take, input or navigation from its pause check to the end of its
    /// dispatch; None for the person at this machine.
    pub(crate) async fn remote_gate(
        &self,
        remote: bool,
    ) -> Option<tokio::sync::RwLockReadGuard<'_, ()>> {
        if remote {
            Some(self.remote_gate.read().await)
        } else {
            None
        }
    }

    /// Ends every remote viewer's control lease (phones and other machines), releasing held input
    /// and telling each viewer through its revocation callback. The person here keeps theirs.
    pub(crate) fn cut_remote(&self, hub: Arc<BrowserLiveFramesHub>) -> LiveViewRemoteState {
        let mut release_keys: Vec<TabControlKey> = Vec::new();
        let (removed, state) = {
            let mut leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
            let mut pending = self
                .pending_releases
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let keys: Vec<TabControlKey> = leases
                .iter()
                .filter(|(_, lease)| lease.remote.is_some())
                .map(|(k, _)| k.clone())
                .collect();
            let mut out = Vec::with_capacity(keys.len());
            for key in keys {
                if let Some(lease) = leases.remove(&key) {
                    if lease.ready {
                        queue_pending_release(&mut pending, &mut release_keys, key, &lease);
                    }
                    out.push(lease);
                }
            }
            self.clear_remote_pause_locked();
            let state = self.publish_remote_locked(&leases);
            (out, state)
        };
        self.notify_revoked_leases(&hub, removed);
        self.spawn_pending_release_drain(hub, release_keys);
        self.prune_tab_op_locks();
        state
    }

    /// Republishes remote sessions from `leases` (held by the caller) and returns the new state.
    pub(super) fn publish_remote_locked(
        &self,
        leases: &HashMap<TabControlKey, ControlLease>,
    ) -> LiveViewRemoteState {
        let mut sessions: Vec<LiveViewRemoteSession> = leases
            .values()
            .filter(|lease| lease.ready)
            .filter_map(|lease| {
                Some(LiveViewRemoteSession {
                    thread_id: lease.thread_id.clone(),
                    surface: PreviewFrameSurface::Browser,
                    tab_id: ScreenRelayTabId::new(lease.tab_ref.tab_id.as_str()),
                    viewer: lease.remote?,
                })
            })
            .collect();
        sessions.sort_by(|a, b| {
            (a.thread_id.as_str(), a.tab_id.as_ref().map(|t| t.as_str()))
                .cmp(&(b.thread_id.as_str(), b.tab_id.as_ref().map(|t| t.as_str())))
        });
        // A pending remote takeover keeps the pause: it is refused when it completes.
        if !leases.values().any(|lease| lease.remote.is_some())
            && self.remote_paused.load(Ordering::SeqCst)
        {
            self.clear_remote_pause_locked();
        }
        let next = LiveViewRemoteState {
            sessions,
            paused: self.remote_paused.load(Ordering::SeqCst)
                && self.remote_pause_confirmed.load(Ordering::SeqCst),
        };
        self.remote_state.send_if_modified(|current| {
            if *current == next {
                false
            } else {
                *current = next.clone();
                true
            }
        });
        next
    }
}
