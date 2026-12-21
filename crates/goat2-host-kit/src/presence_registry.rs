//! Multi-client presence registry owned by the host.
//!
//! Tracks live WebSocket UI and paired phone connections so the doorbell knows whether an active
//! desktop/web surface is currently focused and visible. Paired phone sockets are forced to
//! `ClientSurfaceKind::Mobile` by the host so a remote phone cannot spoof desktop presence.

use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};

use goat2_contracts::ClientSurfaceKind;

/// Maximum staleness before a desktop/web presence entry expires without a heartbeat.
pub const DESKTOP_PRESENCE_TTL: Duration = Duration::from_secs(60);
/// Maximum staleness before a mobile presence entry expires without a heartbeat.
pub const MOBILE_PRESENCE_TTL: Duration = Duration::from_secs(30);
/// Maximum thread IDs stored per connection to bound memory.
const MAX_ACTIVE_THREADS_PER_CONN: usize = 16;

/// Snapshot sent by a client via `ClientFrame::SetClientPresence`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresenceUpdate {
    pub seq: u64,
    pub device_kind: ClientSurfaceKind,
    pub focused: bool,
    pub visible: bool,
    pub mode: Option<String>,
    pub active_thread_ids: Vec<String>,
    pub selected_inbox_request_id: Option<String>,
    pub voice_active: bool,
    pub banners_deliverable: bool,
}

#[derive(Debug, Clone)]
struct PresenceEntry {
    seq: u64,
    surface: ClientSurfaceKind,
    focused: bool,
    visible: bool,
    mode: Option<String>,
    active_thread_ids: Vec<String>,
    selected_inbox_request_id: Option<String>,
    voice_active: bool,
    banners_deliverable: bool,
    updated_at: Instant,
}

impl PresenceEntry {
    fn ttl(&self) -> Duration {
        match self.surface {
            ClientSurfaceKind::Desktop | ClientSurfaceKind::Web => DESKTOP_PRESENCE_TTL,
            ClientSurfaceKind::Mobile => MOBILE_PRESENCE_TTL,
        }
    }

    fn is_live(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.updated_at) <= self.ttl()
    }

    fn is_desktop_surface(&self) -> bool {
        matches!(
            self.surface,
            ClientSurfaceKind::Desktop | ClientSurfaceKind::Web
        )
    }

    fn is_active_desktop(&self, now: Instant) -> bool {
        self.is_desktop_surface() && self.is_live(now) && self.focused && self.visible
    }
}

/// Thread-safe registry of live client surface presence snapshots keyed by WS `conn_id`.
#[derive(Debug, Default)]
pub struct PresenceRegistry {
    entries: Mutex<HashMap<u64, PresenceEntry>>,
    /// Cross-device dismissals for the connections that registered presence (N-2).
    dismissals: crate::notification_dismiss::DismissHub,
}

impl PresenceRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// The host-wide `notification_dismissed` broadcast.
    pub fn dismissals(&self) -> &crate::notification_dismiss::DismissHub {
        &self.dismissals
    }

    /// Records a presence update for `conn_id` at `now`.
    ///
    /// - When `is_phone` is `true`, the surface is forced to `ClientSurfaceKind::Mobile`.
    /// - Frames with `seq < last_seq` are ignored.
    /// - Frames with `seq == last_seq` refresh the entry's TTL without overwriting state.
    /// - Returns `true` when active-desktop status transitioned from `true` to `false` (caller
    ///   should wake the doorbell so held mobile notifications flush immediately).
    pub fn update_at(
        &self,
        conn_id: u64,
        is_phone: bool,
        update: PresenceUpdate,
        now: Instant,
    ) -> bool {
        let surface = if is_phone {
            ClientSurfaceKind::Mobile
        } else {
            update.device_kind
        };
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let had_active_desktop = entries.values().any(|e| e.is_active_desktop(now));
        if let Some(existing) = entries.get_mut(&conn_id) {
            if update.seq < existing.seq {
                return false;
            }
            if update.seq == existing.seq {
                existing.updated_at = now;
                return false;
            }
        }
        let active_thread_ids = update
            .active_thread_ids
            .into_iter()
            .filter(|id| !id.trim().is_empty())
            .take(MAX_ACTIVE_THREADS_PER_CONN)
            .collect();
        entries.insert(
            conn_id,
            PresenceEntry {
                seq: update.seq,
                surface,
                focused: update.focused,
                visible: update.visible,
                mode: update.mode.filter(|m| !m.trim().is_empty()),
                active_thread_ids,
                selected_inbox_request_id: update
                    .selected_inbox_request_id
                    .filter(|id| !id.trim().is_empty()),
                voice_active: update.voice_active,
                banners_deliverable: update.banners_deliverable,
                updated_at: now,
            },
        );
        let has_active_desktop = entries.values().any(|e| e.is_active_desktop(now));
        had_active_desktop && !has_active_desktop
    }

    pub fn update(&self, conn_id: u64, is_phone: bool, update: PresenceUpdate) -> bool {
        self.update_at(conn_id, is_phone, update, Instant::now())
    }

    /// Removes `conn_id` on WebSocket close. Returns `true` if that caused `has_active_desktop`
    /// to transition from `true` to `false`.
    pub fn disconnect_at(&self, conn_id: u64, now: Instant) -> bool {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let had_active_desktop = entries.values().any(|e| e.is_active_desktop(now));
        entries.remove(&conn_id);
        let has_active_desktop = entries.values().any(|e| e.is_active_desktop(now));
        had_active_desktop && !has_active_desktop
    }

    pub fn disconnect(&self, conn_id: u64) -> bool {
        self.disconnect_at(conn_id, Instant::now())
    }

    /// True if at least one unexpired `Desktop` or `Web` connection is both `focused` and `visible`.
    /// Mobile connections never count as an active desktop, and `voice_active` alone never holds.
    pub fn has_active_desktop_at(&self, now: Instant) -> bool {
        let entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        entries.values().any(|e| e.is_active_desktop(now))
    }

    pub fn has_active_desktop(&self) -> bool {
        self.has_active_desktop_at(Instant::now())
    }

    /// True if at least one active (`focused && visible`, unexpired) desktop/web connection is
    /// currently displaying `thread_id`. Mobile connections never suppress other devices.
    pub fn is_viewing_thread_on_desktop_at(&self, thread_id: &str, now: Instant) -> bool {
        let entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        entries.values().any(|e| {
            e.is_active_desktop(now) && e.active_thread_ids.iter().any(|id| id == thread_id)
        })
    }

    /// True if at least one active desktop/web connection is focused on Inbox.
    pub fn is_viewing_inbox_on_desktop_at(&self, now: Instant) -> bool {
        let entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        entries
            .values()
            .any(|e| e.is_active_desktop(now) && e.mode.as_deref() == Some("inbox"))
    }

    /// Number of currently tracked live connections (diagnostic/test helper).
    pub fn live_count_at(&self, now: Instant) -> usize {
        let entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        entries.values().filter(|e| e.is_live(now)).count()
    }

    /// Whether any interactive UI or mobile client currently holds a live presence snapshot.
    pub fn has_live_client(&self) -> bool {
        self.live_count_at(Instant::now()) > 0
    }

    /// Whether any active desktop/web connection currently has voice capture active.
    pub fn any_voice_active_at(&self, now: Instant) -> bool {
        let entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        entries
            .values()
            .any(|e| e.is_live(now) && e.voice_active && e.banners_deliverable)
    }

    /// Whether any active desktop/web connection has `selected_inbox_request_id == Some(request_id)`.
    pub fn is_viewing_inbox_request_on_desktop_at(&self, request_id: &str, now: Instant) -> bool {
        let entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        entries.values().any(|e| {
            e.is_active_desktop(now) && e.selected_inbox_request_id.as_deref() == Some(request_id)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn desktop_update(seq: u64, focused: bool, visible: bool) -> PresenceUpdate {
        PresenceUpdate {
            seq,
            device_kind: ClientSurfaceKind::Desktop,
            focused,
            visible,
            mode: Some("threads".into()),
            active_thread_ids: vec!["thr_1".into()],
            selected_inbox_request_id: None,
            voice_active: false,
            banners_deliverable: true,
        }
    }

    #[test]
    fn phone_socket_cannot_spoof_desktop_presence() {
        let reg = PresenceRegistry::new();
        let t0 = Instant::now();
        // Phone claims Desktop + focused + visible, but host forces Mobile via is_phone = true.
        reg.update_at(1, true, desktop_update(1, true, true), t0);
        assert!(!reg.has_active_desktop_at(t0));
        assert!(!reg.is_viewing_thread_on_desktop_at("thr_1", t0));
        assert_eq!(reg.live_count_at(t0), 1);
        // Mobile expires after 30s TTL.
        assert_eq!(reg.live_count_at(t0 + Duration::from_secs(31)), 0);
    }

    #[test]
    fn multi_window_or_ttl_and_disconnect_transition() {
        let reg = PresenceRegistry::new();
        let t0 = Instant::now();
        reg.update_at(1, false, desktop_update(1, true, true), t0);
        reg.update_at(2, false, desktop_update(1, false, true), t0);
        assert!(reg.has_active_desktop_at(t0));
        assert!(reg.is_viewing_thread_on_desktop_at("thr_1", t0));

        // Disconnecting unfocused window does not drop active desktop.
        assert!(!reg.disconnect_at(2, t0));
        assert!(reg.has_active_desktop_at(t0));

        // Disconnecting last focused window flips active desktop to false.
        assert!(reg.disconnect_at(1, t0));
        assert!(!reg.has_active_desktop_at(t0));
    }

    #[test]
    fn stale_seq_dropped_equal_seq_refreshes_ttl() {
        let reg = PresenceRegistry::new();
        let t0 = Instant::now();
        reg.update_at(1, false, desktop_update(5, true, true), t0);
        // Older seq (4 < 5) with focused=false must be dropped.
        assert!(!reg.update_at(1, false, desktop_update(4, false, false), t0));
        assert!(reg.has_active_desktop_at(t0));

        // Equal seq at t0+50s refreshes TTL without changing focused state.
        let t50 = t0 + Duration::from_secs(50);
        reg.update_at(1, false, desktop_update(5, false, false), t50);
        assert!(reg.has_active_desktop_at(t0 + Duration::from_secs(90)));
        assert!(!reg.has_active_desktop_at(t50 + Duration::from_secs(61)));
    }

    #[test]
    fn unfocused_or_hidden_or_voice_only_never_holds_desktop() {
        let reg = PresenceRegistry::new();
        let t0 = Instant::now();
        let mut hidden_voice = desktop_update(1, true, false);
        hidden_voice.voice_active = true;
        reg.update_at(1, false, hidden_voice, t0);
        assert!(!reg.has_active_desktop_at(t0));
        assert!(!reg.is_viewing_thread_on_desktop_at("thr_1", t0));
        assert!(reg.any_voice_active_at(t0));
    }
}
