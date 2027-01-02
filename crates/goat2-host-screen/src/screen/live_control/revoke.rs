//! Synchronous lease release, external revocation, and pending `HumanReleaseControl` queueing.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use goat2_contracts::screen_relay::{ScreenRelayTabId, ScreenTabRef, ScreenTabRequest};
use goat2_contracts::{LiveViewControlState, LiveViewController, PreviewFrameSurface, ThreadId};
use tokio::time::Instant;

use super::{ControlLease, LiveControlTable, PendingReleasesMap, TabControlKey};
use crate::screen::live_frames::BrowserLiveFramesHub;

pub(super) fn queue_pending_release(
    pending: &mut PendingReleasesMap,
    release_keys: &mut Vec<TabControlKey>,
    key: TabControlKey,
    lease: &ControlLease,
) {
    pending
        .entry(key.clone())
        .or_default()
        .push((lease.thread_id.clone(), lease.tab_ref.clone()));
    release_keys.push(key);
}

pub(super) fn revoked_control_state(
    thread_id: ThreadId,
    tab_id: &str,
    generation: u64,
) -> LiveViewControlState {
    LiveViewControlState {
        thread_id,
        surface: PreviewFrameSurface::Browser,
        tab_id: ScreenRelayTabId::new(tab_id),
        controller: LiveViewController::None,
        can_operate: false,
        generation,
        viewport_width: None,
        viewport_height: None,
    }
}

impl LiveControlTable {
    /// Synchronously clears matching leases held by `conn_id` for `thread_id` (and optional
    /// `tab_id`) and spawns serialized `HumanReleaseControl` cleanup under `tab_op_lock`.
    /// Never blocks or fails under queue backpressure, so `Unsubscribe`, `sub_id` replacement,
    /// and explicit "Give back" releases cannot be dropped by a burst of queued inputs (Rules 4 & 5).
    pub(crate) fn release_thread_for_connection(
        &self,
        hub: Arc<BrowserLiveFramesHub>,
        conn_id: u64,
        thread_id: &ThreadId,
        tab_id: Option<&str>,
        preserve_explicit_locks: bool,
    ) -> LiveViewControlState {
        let mut release_keys: Vec<TabControlKey> = Vec::new();
        let (removed, other_viewer): (Vec<(String, ThreadId)>, bool) = {
            let mut leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
            let mut pending = self
                .pending_releases
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let mut keys: Vec<TabControlKey> = leases
                .iter()
                .filter(|((tid, tb), lease)| {
                    lease.owner_conn_id == conn_id
                        && tid == thread_id.as_str()
                        && tab_id.is_none_or(|wanted| wanted == tb)
                })
                .map(|(k, _)| k.clone())
                .collect();
            keys.sort();
            let mut out = Vec::with_capacity(keys.len());
            for key in keys {
                self.cancel_decay_task(&key, &hub);
                if let Some(lease) = leases.remove(&key) {
                    hub.set_human_takeover(
                        &lease.thread_id,
                        Some(lease.tab_ref.tab_id.as_str()),
                        false,
                    );
                    if preserve_explicit_locks {
                        hub.cobrowsing().yield_tab_if_not_locked(
                            &lease.thread_id,
                            lease.tab_ref.tab_id.as_str(),
                        );
                    } else {
                        hub.cobrowsing()
                            .yield_tab(&lease.thread_id, lease.tab_ref.tab_id.as_str());
                    }
                    if lease.ready {
                        queue_pending_release(&mut pending, &mut release_keys, key, &lease);
                    }
                    out.push((lease.tab_ref.tab_id.as_str().to_owned(), lease.thread_id));
                }
            }
            self.publish_remote_locked(&leases);
            let other = out.is_empty()
                && leases.iter().any(|((tid, tb), lease)| {
                    lease.owner_conn_id != conn_id
                        && tid == thread_id.as_str()
                        && tab_id.is_none_or(|wanted| wanted == tb)
                });
            (out, other)
        };
        let gen_next = self.next_lease_id.fetch_add(1, Ordering::AcqRel);
        let last_tab_id = removed
            .last()
            .and_then(|(tb, _)| ScreenRelayTabId::new(tb.as_str()))
            .or_else(|| tab_id.and_then(ScreenRelayTabId::new));
        let released_any = !removed.is_empty();
        if released_any {
            hub.notify_worker();
            self.spawn_pending_release_drain(hub, release_keys);
        }
        self.prune_tab_op_locks();
        LiveViewControlState {
            thread_id: thread_id.clone(),
            surface: PreviewFrameSurface::Browser,
            tab_id: last_tab_id,
            controller: if released_any {
                LiveViewController::Agent
            } else if other_viewer {
                LiveViewController::AnotherViewer
            } else {
                LiveViewController::None
            },
            can_operate: true,
            generation: gen_next,
            viewport_width: None,
            viewport_height: None,
        }
    }

    /// Synchronously clears every lease held by `conn_id` and queues serialized `HumanReleaseControl`
    /// cleanup so held keys/buttons never outlive a disconnected/revoked viewer and can never race
    /// ahead of or behind a subsequent viewer's takeover.
    pub(crate) fn release_all_for_connection(&self, hub: Arc<BrowserLiveFramesHub>, conn_id: u64) {
        let mut release_keys: Vec<TabControlKey> = Vec::new();
        let removed_any = {
            let mut leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
            let mut pending = self
                .pending_releases
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let keys: Vec<TabControlKey> = leases
                .iter()
                .filter(|(_, lease)| lease.owner_conn_id == conn_id)
                .map(|(k, _)| k.clone())
                .collect();
            let mut count = 0usize;
            for key in keys {
                self.cancel_decay_task(&key, &hub);
                if let Some(lease) = leases.remove(&key) {
                    hub.set_human_takeover(
                        &lease.thread_id,
                        Some(lease.tab_ref.tab_id.as_str()),
                        false,
                    );
                    hub.cobrowsing()
                        .yield_tab_if_not_locked(&lease.thread_id, lease.tab_ref.tab_id.as_str());
                    if lease.ready {
                        queue_pending_release(&mut pending, &mut release_keys, key, &lease);
                    }
                    count += 1;
                }
            }
            self.publish_remote_locked(&leases);
            count > 0
        };
        if !removed_any {
            self.prune_tab_op_locks();
            return;
        }
        hub.notify_worker();
        self.spawn_pending_release_drain(hub, release_keys);
        self.prune_tab_op_locks();
    }

    /// Revokes any active lease matching `tab_ref` (thread key + tab id) after tab close or
    /// indeterminate owner transition and notifies the owning viewer synchronously.
    /// When `send_browser_release` is true (non-closed indeterminate transition), also dispatches
    /// serialized `HumanReleaseControl` cleanup so held keys/buttons cannot stay stuck.
    pub(crate) fn revoke_by_tab_ref(
        &self,
        hub: Arc<BrowserLiveFramesHub>,
        tab_ref: &ScreenTabRef,
        send_browser_release: bool,
    ) {
        let mut release_keys: Vec<TabControlKey> = Vec::new();
        let removed: Vec<ControlLease> = {
            let mut leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
            let mut pending = self
                .pending_releases
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let keys: Vec<TabControlKey> = leases
                .iter()
                .filter(|(_, lease)| {
                    lease.tab_ref.thread_id == tab_ref.thread_id
                        && lease.tab_ref.tab_id == tab_ref.tab_id
                })
                .map(|(k, _)| k.clone())
                .collect();
            let mut out = Vec::with_capacity(keys.len());
            for key in keys {
                self.cancel_decay_task(&key, &hub);
                if let Some(lease) = leases.remove(&key) {
                    if send_browser_release && lease.ready {
                        queue_pending_release(&mut pending, &mut release_keys, key, &lease);
                    }
                    out.push(lease);
                }
            }
            self.publish_remote_locked(&leases);
            out
        };
        self.notify_revoked_leases(&hub, removed);
        self.spawn_pending_release_drain(hub, release_keys);
        self.prune_tab_op_locks();
    }

    /// Immediately yields every live-view takeover lease on `thread_id` (chat-send instant yield).
    pub(crate) fn yield_thread_control(
        &self,
        hub: Arc<BrowserLiveFramesHub>,
        thread_id: &ThreadId,
        local_desktop_tabs: &[String],
    ) {
        let mut release_keys: Vec<TabControlKey> = Vec::new();
        let removed: Vec<ControlLease> = {
            let mut leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
            let mut pending = self
                .pending_releases
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let keys: Vec<TabControlKey> = leases
                .keys()
                .filter(|(tid, _)| tid == thread_id.as_str())
                .cloned()
                .collect();
            let mut out = Vec::with_capacity(keys.len());
            for key in keys {
                self.cancel_decay_task(&key, &hub);
                if let Some(lease) = leases.remove(&key) {
                    if lease.ready {
                        queue_pending_release(&mut pending, &mut release_keys, key, &lease);
                    }
                    out.push(lease);
                }
            }
            self.publish_remote_locked(&leases);
            out
        };
        let remote_tabs: Vec<String> = removed
            .iter()
            .map(|l| l.tab_ref.tab_id.as_str().to_owned())
            .collect();
        self.notify_revoked_leases(&hub, removed);
        self.spawn_local_desktop_releases(&hub, thread_id, local_desktop_tabs, &remote_tabs);
        self.spawn_pending_release_drain(hub, release_keys);
        self.prune_tab_op_locks();
    }

    /// Immediately yields any live-view takeover lease on `(thread_id, tab_id)` (decay expiry or
    /// login/2FA auto-return).
    pub(crate) fn yield_tab_control(
        &self,
        hub: Arc<BrowserLiveFramesHub>,
        thread_id: &ThreadId,
        tab_id: &str,
        was_local_desktop: bool,
    ) {
        let bare = crate::screen::supervisor::clean_tab_id(Some(tab_id))
            .unwrap_or_else(|| tab_id.to_owned());
        let mut release_keys: Vec<TabControlKey> = Vec::new();
        let removed: Vec<ControlLease> = {
            let mut leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
            let mut pending = self
                .pending_releases
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let keys: Vec<TabControlKey> = leases
                .keys()
                .filter(|(tid, tb)| {
                    tid == thread_id.as_str()
                        && (tb == tab_id
                            || crate::screen::supervisor::clean_tab_id(Some(tb.as_str()))
                                .as_deref()
                                == Some(bare.as_str()))
                })
                .cloned()
                .collect();
            let mut out = Vec::with_capacity(keys.len());
            for key in keys {
                self.cancel_decay_task(&key, &hub);
                if let Some(lease) = leases.remove(&key) {
                    if lease.ready {
                        queue_pending_release(&mut pending, &mut release_keys, key, &lease);
                    }
                    out.push(lease);
                }
            }
            self.publish_remote_locked(&leases);
            out
        };
        let remote_tabs: Vec<String> = removed
            .iter()
            .map(|l| l.tab_ref.tab_id.as_str().to_owned())
            .collect();
        self.notify_revoked_leases(&hub, removed);
        if was_local_desktop {
            self.spawn_local_desktop_releases(
                &hub,
                thread_id,
                std::slice::from_ref(&bare),
                &remote_tabs,
            );
        }
        self.spawn_pending_release_drain(hub, release_keys);
        self.prune_tab_op_locks();
    }

    fn spawn_local_desktop_releases(
        &self,
        hub: &Arc<BrowserLiveFramesHub>,
        thread_id: &ThreadId,
        local_tabs: &[String],
        already_remote_tabs: &[String],
    ) {
        if local_tabs.is_empty() {
            return;
        }
        let Ok(rt) = tokio::runtime::Handle::try_current() else {
            return;
        };
        for local_tab in local_tabs {
            if already_remote_tabs.iter().any(|r| {
                r == local_tab
                    || crate::screen::supervisor::clean_tab_id(Some(r.as_str())).as_deref()
                        == Some(local_tab.as_str())
            }) {
                continue;
            }
            let Some(tab_ref) = hub
                .port()
                .resolve_live_tab(thread_id, Some(local_tab.as_str()))
                .or_else(|| {
                    hub.port()
                        .resolve_closable_tab(thread_id, local_tab.as_str())
                })
            else {
                continue;
            };
            let key = (
                thread_id.as_str().to_owned(),
                tab_ref.tab_id.as_str().to_owned(),
            );
            let op_lock = self.tab_op_lock_pub(&key);
            let hub_rel = Arc::clone(hub);
            let tid = thread_id.clone();
            rt.spawn(async move {
                let _guard = op_lock.lock().await;
                let _ = hub_rel
                    .port()
                    .send_live_frame(
                        &tid,
                        ScreenTabRequest::HumanReleaseControl { tab_ref },
                        Instant::now() + Duration::from_secs(2),
                    )
                    .await;
            });
        }
    }

    /// Revokes any active lease on `tab_ref` whose generation is older than the new tab generation
    /// (for example after Electron `guest_replaced` or local desktop human takeover).
    pub(crate) fn revoke_stale_generation(
        &self,
        hub: &BrowserLiveFramesHub,
        tab_ref: &ScreenTabRef,
    ) {
        let removed: Vec<ControlLease> = {
            let mut leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
            let keys: Vec<TabControlKey> = leases
                .iter()
                .filter(|(_, lease)| {
                    lease.tab_ref.thread_id == tab_ref.thread_id
                        && lease.tab_ref.tab_id == tab_ref.tab_id
                        && lease.tab_ref.generation != tab_ref.generation
                })
                .map(|(k, _)| k.clone())
                .collect();
            let removed: Vec<ControlLease> = keys
                .into_iter()
                .filter_map(|k| {
                    self.cancel_decay_task(&k, hub);
                    leases.remove(&k)
                })
                .collect();
            self.publish_remote_locked(&leases);
            removed
        };
        self.notify_revoked_leases(hub, removed);
        self.prune_tab_op_locks();
    }

    /// Fail-closed revocation of every active lease after desktop owner broadcast lag, spawning
    /// serialized `HumanReleaseControl` cleanup so held keys/buttons and browser takeover clear.
    pub(crate) fn revoke_all(&self, hub: Arc<BrowserLiveFramesHub>) {
        let mut release_keys: Vec<TabControlKey> = Vec::new();
        let removed: Vec<ControlLease> = {
            let mut leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
            let mut pending = self
                .pending_releases
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let mut out = Vec::with_capacity(leases.len());
            for (key, lease) in leases.drain() {
                self.cancel_decay_task(&key, &hub);
                if lease.ready {
                    queue_pending_release(&mut pending, &mut release_keys, key, &lease);
                }
                out.push(lease);
            }
            self.publish_remote_locked(&leases);
            out
        };
        self.notify_revoked_leases(&hub, removed);
        self.spawn_pending_release_drain(hub, release_keys);
        self.prune_tab_op_locks();
    }

    pub(super) fn notify_revoked_leases(
        &self,
        hub: &BrowserLiveFramesHub,
        removed: Vec<ControlLease>,
    ) {
        if removed.is_empty() {
            return;
        }
        for lease in removed {
            hub.set_human_takeover(&lease.thread_id, Some(lease.tab_ref.tab_id.as_str()), false);
            let gen_next = self.next_lease_id.fetch_add(1, Ordering::AcqRel);
            if let Some(cb) = lease.on_revoked {
                cb(revoked_control_state(
                    lease.thread_id,
                    lease.tab_ref.tab_id.as_str(),
                    gen_next,
                ));
            }
        }
        hub.notify_worker();
    }
}
