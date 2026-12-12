//! Relay uplink loss: a member link pinned on a relay whose uplink went down dials again.

use super::*;

/// A relay URL as the snapshot and a pipe's path line may each spell it: lowercase, no trailing slash.
pub(super) fn relay_key(url: &str) -> String {
    url.trim().trim_end_matches('/').to_ascii_lowercase()
}

impl PenLinks {
    /// The members whose card link's recorded path is one of the `lost` relays.
    fn links_on_relays(&self, lost: &HashSet<String>) -> Vec<String> {
        self.relay_counters
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .filter(|(_, e)| {
                e.active_path == Some(MachinePath::Relay)
                    && e.active_relay_url
                        .as_deref()
                        .is_some_and(|u| lost.contains(&relay_key(u)))
            })
            .map(|(node, _)| node.clone())
            .collect()
    }

    /// The relays in lost no longer have an uplink (the node's snapshot shows them connecting, replaced or gone): every
    /// member whose card link currently runs through one of them is detached and attached again at once (cards and
    /// cursor kept), and its pooled multiplexed stream closed, so it redials over a live relay or a direct path
    /// instead of sitting on a dead one until the silence timeout. Links on other relays or direct are untouched.
    /// Returns the retired members' Pen node ids.
    pub fn retire_links_on_lost_relays(self: &Arc<Self>, lost: &[String]) -> Vec<String> {
        let lost: HashSet<String> = lost.iter().map(|u| relay_key(u)).collect();
        if lost.is_empty() {
            return Vec::new();
        }
        // A first read without the lock only skips the lock when nothing runs on a lost relay.
        if self.links_on_relays(&lost).is_empty() {
            return Vec::new();
        }
        #[cfg(test)]
        if let Some(hook) = self
            .retire_hook
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take()
        {
            hook();
        }
        let mut retired: Vec<String> = Vec::new();
        {
            let _reconcile = self
                .reconcile_lock
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if self.stopped.load(Ordering::SeqCst) {
                return Vec::new();
            }
            // Read again under the lock (P15-9, A-Gate R1): a direct candidate that committed since the first read
            // recorded its path under this lock, and its promoted link is not on the lost relay any more.
            let on_lost = self.links_on_relays(&lost);
            let mut to_detach: Vec<String> = Vec::new();
            {
                let mut held = self.members.lock().unwrap_or_else(|p| p.into_inner());
                for node in &on_lost {
                    let Some(m) = held.get_mut(node) else {
                        continue;
                    };
                    let Some(device) = self.bindings.device_of(node) else {
                        continue;
                    };
                    if !self.links.has_link(&device) {
                        continue;
                    }
                    // a new link generation: callbacks from the pinned link change nothing
                    m.link_gen = self.next_gen();
                    m.link_status = None;
                    m.connected = false;
                    to_detach.push(device);
                    retired.push(node.clone());
                }
            }
            for node in &retired {
                self.record_connection_disconnected(node);
            }
            // Detached, not Left: the machine keeps its cards and cursor, and the reconcile below attaches it again
            for device in &to_detach {
                self.links.detach(device);
            }
            for node in &retired {
                self.close_mux_peer(node);
            }
            self.reconcile_links_locked();
        }
        if !retired.is_empty() {
            tracing::info!(target: "goat2_host_mesh::pen_links",
                members = retired.len(),
                "relay lost its uplink: links through it dial again"
            );
            self.notify_change();
        }
        retired
    }
}

#[cfg(test)]
#[path = "relay_uplink_tests.rs"]
mod tests;
