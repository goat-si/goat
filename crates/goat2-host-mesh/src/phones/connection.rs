//! Phone connection tracking, throttled `lastSeenAt` persistence, and Pen registration sync.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{PhoneInviteEndReason, PhonePairingOutcome};
use goat2_mesh::pen::{OpError, Registration};

use super::Phones;
use super::types::{Decision, InviteEnd, NodeInfo, Store, now_ms, rfc3339_ms, rows};

/// Minimum interval between disk writes to persist `lastSeenAt` for repeated connects from the
/// same phone (final disconnects flush promptly so `phones.json` stays current).
pub(super) const LAST_SEEN_PERSIST_INTERVAL: Duration = Duration::from_secs(60);

/// Coordinated throttled disk persistence state for `lastSeenAt` updates.
/// Lock order: NEVER acquire `list` or `connected` while holding `last_seen_persist`.
#[derive(Default)]
pub(super) struct LastSeenPersist {
    last_persisted: BTreeMap<String, tokio::time::Instant>,
    dirty_phones: BTreeSet<String>,
    flush_at: Option<tokio::time::Instant>,
    worker_running: bool,
    #[cfg(test)]
    flush_count: u64,
}

/// RAII guard for one open phone WebSocket stream: marks the phone connected and updates
/// `last_seen_at` on creation, and decrements the count and refreshes `last_seen_at` on drop.
pub struct PhoneConnectionGuard {
    phones: Arc<Phones>,
    phone_id: String,
}

impl Drop for PhoneConnectionGuard {
    fn drop(&mut self) {
        self.phones.disconnect(&self.phone_id);
    }
}

impl Phones {
    /// Marks one open stream for a listed `(id, noise_pub)` phone, recording `last_seen_at` and
    /// returning a RAII guard that updates `connected` and `last_seen_at` on drop. Returns `None`
    /// if the phone is not currently listed.
    pub fn connect(self: &Arc<Self>, id: &str, noise_pub: &str) -> Option<PhoneConnectionGuard> {
        let snapshot = {
            let mut list = self.list.lock().unwrap_or_else(|p| p.into_inner());
            let phone = list.iter_mut().find(|p| {
                p.id == id && p.noise_pub == noise_pub && p.trust_level.known().is_some()
            })?;
            phone.last_seen_at = Some(rfc3339_ms(now_ms()));
            let mut connected = self.connected.lock().unwrap_or_else(|p| p.into_inner());
            *connected.entry(id.to_owned()).or_insert(0) += 1;
            rows(&list, &connected)
        };
        self.feed.send_replace(snapshot);
        self.schedule_last_seen_persist(id, false);
        Some(PhoneConnectionGuard {
            phones: self.clone(),
            phone_id: id.to_owned(),
        })
    }

    fn disconnect(self: &Arc<Self>, id: &str) {
        let (snapshot, final_close) = {
            let mut list = self.list.lock().unwrap_or_else(|p| p.into_inner());
            let mut connected = self.connected.lock().unwrap_or_else(|p| p.into_inner());
            let final_close = match connected.get_mut(id) {
                Some(count) if *count <= 1 => {
                    connected.remove(id);
                    true
                }
                Some(count) => {
                    *count -= 1;
                    false
                }
                None => true,
            };
            let snapshot = if let Some(phone) = list.iter_mut().find(|p| p.id == id) {
                phone.last_seen_at = Some(rfc3339_ms(now_ms()));
                Some(rows(&list, &connected))
            } else {
                None
            };
            (snapshot, final_close)
        };
        if let Some(snapshot) = snapshot {
            self.feed.send_replace(snapshot);
            self.schedule_last_seen_persist(id, final_close);
        }
    }

    /// Schedules throttled persistence of `lastSeenAt` to `phones.json` without blocking the caller.
    /// Repeated connects from the same phone coalesce to at most one write per
    /// [`LAST_SEEN_PERSIST_INTERVAL`] (60s); a final disconnect (`immediate = true`) flushes promptly.
    /// Never runs when `own_list` is false (e.g. after an unreadable `phones.json` was moved aside).
    fn schedule_last_seen_persist(self: &Arc<Self>, id: &str, immediate: bool) {
        if !matches!(self.store, Store::File { .. })
            || !self.own_list.load(std::sync::atomic::Ordering::SeqCst)
        {
            return;
        }
        let now = tokio::time::Instant::now();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let spawn = {
                let mut state = self
                    .last_seen_persist
                    .lock()
                    .unwrap_or_else(|p| p.into_inner());
                state.dirty_phones.insert(id.to_owned());
                let target = if immediate {
                    now
                } else {
                    match state.last_persisted.get(id) {
                        Some(&prev)
                            if now.saturating_duration_since(prev) < LAST_SEEN_PERSIST_INTERVAL =>
                        {
                            prev + LAST_SEEN_PERSIST_INTERVAL
                        }
                        _ => now,
                    }
                };
                state.flush_at = Some(state.flush_at.map_or(target, |cur| cur.min(target)));
                if state.worker_running {
                    false
                } else {
                    state.worker_running = true;
                    true
                }
            };
            if spawn {
                let weak = Arc::downgrade(self);
                handle.spawn(async move {
                    Phones::run_last_seen_flusher(weak).await;
                });
            }
            self.last_seen_wake.notify_one();
            return;
        }
        // Outside a Tokio runtime (synchronous unit tests): best-effort throttled persist without
        // blocking on `change` or setting `worker_running`.
        let due = {
            let state = self
                .last_seen_persist
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            immediate
                || state.last_persisted.get(id).is_none_or(|&prev| {
                    now.saturating_duration_since(prev) >= LAST_SEEN_PERSIST_INTERVAL
                })
        };
        if !due {
            return;
        }
        let Ok(_change) = self.change.try_lock() else {
            return;
        };
        if !self.own_list.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        if let Err(e) = self.save() {
            tracing::warn!(%e, "phone lastSeenAt could not be saved");
        }
        let live_ids: BTreeSet<String> = self
            .list
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .map(|p| p.id.clone())
            .collect();
        let mut state = self
            .last_seen_persist
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        state.last_persisted.retain(|k, _| live_ids.contains(k));
        if live_ids.contains(id) {
            state.last_persisted.insert(id.to_owned(), now);
        }
    }

    async fn run_last_seen_flusher(weak: std::sync::Weak<Self>) {
        loop {
            let Some(phones) = weak.upgrade() else {
                return;
            };
            let wait_until = {
                let mut state = phones
                    .last_seen_persist
                    .lock()
                    .unwrap_or_else(|p| p.into_inner());
                if !phones.own_list.load(std::sync::atomic::Ordering::SeqCst) {
                    state.dirty_phones.clear();
                    state.flush_at = None;
                    state.worker_running = false;
                    return;
                }
                match state.flush_at {
                    None => {
                        state.worker_running = false;
                        return;
                    }
                    Some(deadline) => {
                        let now = tokio::time::Instant::now();
                        if now < deadline { Some(deadline) } else { None }
                    }
                }
            };
            if let Some(deadline) = wait_until {
                tokio::select! {
                    () = tokio::time::sleep_until(deadline) => {}
                    () = phones.last_seen_wake.notified() => {}
                }
                continue;
            }
            // Serialize disk writes with pairing/revocation mutations under `change`.
            let _change = phones.change.lock().await;
            if !phones.own_list.load(std::sync::atomic::Ordering::SeqCst) {
                let mut state = phones
                    .last_seen_persist
                    .lock()
                    .unwrap_or_else(|p| p.into_inner());
                state.dirty_phones.clear();
                state.flush_at = None;
                continue;
            }
            // Atomically claim the dirty batch BEFORE `save()` snapshots `self.list` so any
            // connect/disconnect arriving while `fsync` is in flight schedules a follow-up write.
            let flushed_ids = {
                let mut state = phones
                    .last_seen_persist
                    .lock()
                    .unwrap_or_else(|p| p.into_inner());
                if state.dirty_phones.is_empty() {
                    state.flush_at = None;
                    continue;
                }
                state.flush_at = None;
                std::mem::take(&mut state.dirty_phones)
            };
            let save_phones = Arc::clone(&phones);
            match tokio::task::spawn_blocking(move || save_phones.save()).await {
                Ok(Ok(())) => {}
                Ok(Err(e)) => tracing::warn!(%e, "phone lastSeenAt could not be saved"),
                Err(e) => tracing::warn!(%e, "phone lastSeenAt save task failed"),
            }
            // Lock order: read live ids from `list` BEFORE locking `last_seen_persist`.
            let live_ids: BTreeSet<String> = phones
                .list
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .iter()
                .map(|p| p.id.clone())
                .collect();
            let finished_at = tokio::time::Instant::now();
            {
                let mut state = phones
                    .last_seen_persist
                    .lock()
                    .unwrap_or_else(|p| p.into_inner());
                state.last_persisted.retain(|id, _| live_ids.contains(id));
                for id in flushed_ids {
                    if live_ids.contains(&id) {
                        state.last_persisted.insert(id, finished_at);
                    }
                }
                #[cfg(test)]
                {
                    state.flush_count += 1;
                }
            }
            #[cfg(test)]
            phones.last_seen_flushed.notify_waiters();
        }
    }

    /// Tests: current number of completed background `lastSeenAt` flushes.
    #[cfg(test)]
    pub(super) fn last_seen_flush_count(&self) -> u64 {
        self.last_seen_persist
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .flush_count
    }

    /// Tests: waits until at least one background `lastSeenAt` flush completes beyond `prev`.
    #[cfg(test)]
    pub(super) async fn wait_last_seen_flush_after(&self, prev: u64) -> u64 {
        loop {
            let notified = self.last_seen_flushed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let cur = self.last_seen_flush_count();
            if cur > prev {
                return cur;
            }
            notified.await;
        }
    }

    fn client_entries(&self) -> Vec<goat2_mesh::pen::ServiceClientEntry> {
        // Every row, unknown trust levels included: the node keeps admitting the phone's Noise key (a
        // vouched list that dropped it would tell the phone it is no longer paired), and this host refuses
        // the delivery itself ([Phones::lists]). Forward pinned `sign_pub` so Pen holds the authoritative
        // approval signer pin per phone.
        self.list
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .map(|p| goat2_mesh::pen::ServiceClientEntry {
                id: p.id.clone(),
                noise_pub: p.noise_pub.clone(),
                sign_pub: p.sign_pub.clone(),
            })
            .collect()
    }

    /// Sends the current list to the node, when a registration is attached. True when the node took it (or no
    /// registration exists: the next one gets the list in attach). A list that is this machine's own is then vouched
    /// for (Pen v1.8): the node tells a phone it does not name that it is no longer listed, which the phone acts on
    /// (GOAT 1 #3472/#3473). Any other list stays unvouched, so the node refuses its phones with the plain 4401 they
    /// recheck (#3584). A node older than 1.8 refuses the vouch and changes nothing.
    pub(super) async fn send(&self) -> bool {
        let registration = self
            .registration
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let Some(registration) = registration else {
            return true;
        };
        let generation = self.next_gen();
        match registration
            .set_clients_with_pins(generation, &self.client_entries())
            .await
        {
            Ok(()) => {
                if !self.own_list.load(std::sync::atomic::Ordering::SeqCst) {
                    return true;
                }
                // The list was taken either way. Without the vouch the node gives the plain 4401, as before v1.8; a vouch
                // left unanswered marks the registration broken, and the next op on it registers again.
                match registration.vouch_clients(generation).await {
                    Ok(()) | Err(OpError::Refused) => {}
                    Err(e) => {
                        tracing::warn!(%e, "the Pen node did not answer the phone list's vouch")
                    }
                }
                true
            }
            Err(e) => {
                tracing::warn!(%e, "the phone list did not reach the Pen node; registering again and sending it again");
                self.rejoin.notify_one();
                false
            }
        }
    }

    /// Keeps sending the list while the node does not take it and a registration exists (1 s, doubling to 30 s);
    /// a new registration gets it in attach anyway.
    pub(super) fn resend_later(self: &Arc<Self>) {
        use std::sync::atomic::Ordering;
        if self.resending.swap(true, Ordering::SeqCst) {
            return;
        }
        let phones = self.clone();
        tokio::spawn(async move {
            let mut wait = std::time::Duration::from_secs(1);
            loop {
                tokio::time::sleep(wait).await;
                let _change = phones.change.lock().await;
                if phones.send().await {
                    break;
                }
                wait = (wait * 2).min(std::time::Duration::from_secs(30));
            }
            phones.resending.store(false, Ordering::SeqCst);
        });
    }

    /// A new registration of the goat2 service: it starts with an empty list, so the current one goes out at once.
    pub async fn attach(self: &Arc<Self>, registration: Arc<Registration>) {
        let _change = self.change.lock().await;
        *self.registration.lock().unwrap_or_else(|p| p.into_inner()) = Some(registration);
        if !self.send().await {
            self.resend_later();
        }
        // Pen is up: replay removals whose account room key rotation it has not taken yet.
        self.flush_room_revocations_later();
    }

    /// The registration ended (its run returned or was aborted): its invite and waiting pairings end with it.
    pub fn detach(&self) {
        *self.registration.lock().unwrap_or_else(|p| p.into_inner()) = None;
        *self.node.lock().unwrap_or_else(|p| p.into_inner()) = None;
        let (ended, invite_end): (Vec<String>, Option<InviteEnd>) = {
            let mut state = self.pairing.lock().unwrap_or_else(|p| p.into_inner());
            let live = state.invite.as_ref().map(|i| i.id.clone());
            let invite_end = live.and_then(|live| {
                state.take_live_invite(&live, PhoneInviteEndReason::Ended, now_ms())
            });
            (state.pending.keys().cloned().collect(), invite_end)
        };
        for id in ended {
            self.end(
                &id,
                Decision::Refused("expired"),
                PhonePairingOutcome::Expired,
            );
        }
        if let Some(end) = invite_end {
            self.announce_invite_end(end);
        }
    }

    /// The node as its latest snapshot shows it (the Pen service sets it on every snapshot).
    pub fn set_node(&self, node: Option<NodeInfo>) {
        *self.node.lock().unwrap_or_else(|p| p.into_inner()) = node;
    }

    /// Tests: the node as the Pen service last set it.
    #[cfg(any(test, feature = "test-support"))]
    pub fn node_for_test(&self) -> Option<NodeInfo> {
        self.node.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// Resolves when a list send failed: the Pen service ends its run and registers again.
    pub async fn rejoin_wanted(&self) {
        self.rejoin.notified().await
    }
}
