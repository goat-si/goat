//! Live preview viewers on one `/mesh/panel_stream` (Part 6A-4): the same per-connection
//! ([crate::ws::MAX_PREVIEW_SUBS_PER_CONNECTION]) and host-wide
//! ([crate::ws::MAX_PREVIEW_SUBS_PER_HOST]) caps as the local UI socket, sharing its host-wide
//! counter, so local and peer viewers together stay under one host budget. Each entry holds its
//! host slot; removing the entry (replace, unsubscribe, revocation) or dropping the whole set
//! (the stream's end) frees it.

use std::collections::HashMap;

use goat2_contracts::{PreviewFrameSurface, ThreadId};

use crate::ws::PreviewHostSlot;

struct PeerPreviewViewer {
    thread_id: ThreadId,
    surface: PreviewFrameSurface,
    _host_slot: PreviewHostSlot,
}

/// Why a new preview subscription was refused: `(reason, message)` for the error frame.
pub(super) type PreviewViewerRefusal = (&'static str, &'static str);

pub(super) struct PeerPreviewViewers {
    viewers: HashMap<String, PeerPreviewViewer>,
    host_counter: &'static std::sync::atomic::AtomicUsize,
    host_max: usize,
}

impl PeerPreviewViewers {
    pub(super) fn new() -> Self {
        Self::with_host_counter(
            &crate::ws::LIVE_PREVIEW_SUBS,
            crate::ws::MAX_PREVIEW_SUBS_PER_HOST,
        )
    }

    fn with_host_counter(
        host_counter: &'static std::sync::atomic::AtomicUsize,
        host_max: usize,
    ) -> Self {
        Self {
            viewers: HashMap::new(),
            host_counter,
            host_max,
        }
    }

    /// Whether `sub_id` may hold a viewer on this stream: it replaces one already here, or the
    /// stream is under its per-connection cap.
    #[cfg(test)]
    pub(super) fn connection_room(&self, sub_id: &str) -> Result<(), PreviewViewerRefusal> {
        if self.viewers.contains_key(sub_id)
            || self.viewers.len() < crate::ws::MAX_PREVIEW_SUBS_PER_CONNECTION
        {
            return Ok(());
        }
        Err((
            crate::ws::PREVIEW_VIEWER_LIMIT,
            crate::ws::PREVIEW_CONNECTION_LIMIT_MESSAGE,
        ))
    }

    /// Takes a viewer slot for a new subscription. The caller has already removed any
    /// subscription under the same subId, so a replace never counts twice.
    pub(super) fn reserve(&self) -> Result<PreviewHostSlot, PreviewViewerRefusal> {
        if self.viewers.len() >= crate::ws::MAX_PREVIEW_SUBS_PER_CONNECTION {
            return Err((
                crate::ws::PREVIEW_VIEWER_LIMIT,
                crate::ws::PREVIEW_CONNECTION_LIMIT_MESSAGE,
            ));
        }
        PreviewHostSlot::acquire_from(self.host_counter, self.host_max).ok_or((
            crate::ws::PREVIEW_VIEWER_LIMIT,
            crate::ws::PREVIEW_HOST_LIMIT_MESSAGE,
        ))
    }

    pub(super) fn insert(
        &mut self,
        sub_id: String,
        thread_id: ThreadId,
        surface: PreviewFrameSurface,
        host_slot: PreviewHostSlot,
    ) {
        self.viewers.insert(
            sub_id,
            PeerPreviewViewer {
                thread_id,
                surface,
                _host_slot: host_slot,
            },
        );
    }

    /// Removes `sub_id` and frees its host slot. Returns its thread and surface when no other
    /// viewer on this stream still watches them, so the caller can give back live control.
    pub(super) fn remove(&mut self, sub_id: &str) -> Option<(ThreadId, PreviewFrameSurface)> {
        let removed = self.viewers.remove(sub_id)?;
        (!self.watches(&removed.thread_id, removed.surface))
            .then(|| (removed.thread_id.clone(), removed.surface))
    }

    /// Whether this stream holds an open preview of `thread_id` on `surface` (Privacy Rule 5:
    /// remote takeover and input need one).
    /// The subscription ids watching `surface`.
    pub(super) fn sub_ids_on(&self, surface: PreviewFrameSurface) -> Vec<String> {
        self.viewers
            .iter()
            .filter(|(_, viewer)| viewer.surface == surface)
            .map(|(id, _)| id.clone())
            .collect()
    }

    pub(super) fn watches(&self, thread_id: &ThreadId, surface: PreviewFrameSurface) -> bool {
        self.viewers
            .values()
            .any(|v| &v.thread_id == thread_id && v.surface == surface)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::ws::{MAX_PREVIEW_SUBS_PER_CONNECTION, MAX_PREVIEW_SUBS_PER_HOST};

    fn open(
        viewers: &mut PeerPreviewViewers,
        sub_id: &str,
        thread: &str,
    ) -> Result<(), PreviewViewerRefusal> {
        // The stream's order: drop any old subscription under this subId, then reserve.
        viewers.remove(sub_id);
        let slot = viewers.reserve()?;
        viewers.insert(
            sub_id.to_owned(),
            ThreadId::new(thread),
            PreviewFrameSurface::Browser,
            slot,
        );
        Ok(())
    }

    #[test]
    fn peer_streams_share_the_local_sockets_host_counter_and_cap() {
        let viewers = PeerPreviewViewers::new();
        assert!(std::ptr::eq(
            viewers.host_counter,
            &crate::ws::LIVE_PREVIEW_SUBS
        ));
        assert_eq!(viewers.host_max, MAX_PREVIEW_SUBS_PER_HOST);
    }

    #[test]
    fn fifth_preview_on_one_peer_stream_is_refused_like_the_local_socket() {
        static HOST: AtomicUsize = AtomicUsize::new(0);
        let mut viewers = PeerPreviewViewers::with_host_counter(&HOST, MAX_PREVIEW_SUBS_PER_HOST);
        for i in 0..MAX_PREVIEW_SUBS_PER_CONNECTION {
            open(&mut viewers, &format!("s{i}"), "t-1").expect("under the per-connection cap");
        }
        assert_eq!(
            open(&mut viewers, "s-extra", "t-1"),
            Err((
                crate::ws::PREVIEW_VIEWER_LIMIT,
                crate::ws::PREVIEW_CONNECTION_LIMIT_MESSAGE
            )),
        );
        assert_eq!(
            HOST.load(Ordering::SeqCst),
            MAX_PREVIEW_SUBS_PER_CONNECTION,
            "a refused viewer holds no host slot"
        );
        // The stream checks this before its own subscription limit, so a fifth new viewer gets
        // the local socket's reason, while re-subscribing a held subId still passes.
        assert_eq!(
            viewers.connection_room("s-extra"),
            Err((
                crate::ws::PREVIEW_VIEWER_LIMIT,
                crate::ws::PREVIEW_CONNECTION_LIMIT_MESSAGE
            )),
        );
        assert_eq!(viewers.connection_room("s0"), Ok(()));
    }

    #[test]
    fn seventeenth_viewer_across_local_and_peer_streams_is_refused() {
        static HOST: AtomicUsize = AtomicUsize::new(0);
        // Local UI sockets hold 12 viewers from the same host-wide counter.
        let local: Vec<_> = (0..12)
            .map(|_| PreviewHostSlot::acquire_from(&HOST, MAX_PREVIEW_SUBS_PER_HOST).unwrap())
            .collect();
        let mut peer_a = PeerPreviewViewers::with_host_counter(&HOST, MAX_PREVIEW_SUBS_PER_HOST);
        let mut peer_b = PeerPreviewViewers::with_host_counter(&HOST, MAX_PREVIEW_SUBS_PER_HOST);
        open(&mut peer_a, "a0", "t-1").unwrap();
        open(&mut peer_a, "a1", "t-1").unwrap();
        open(&mut peer_b, "b0", "t-2").unwrap();
        open(&mut peer_b, "b1", "t-2").unwrap();
        assert_eq!(HOST.load(Ordering::SeqCst), MAX_PREVIEW_SUBS_PER_HOST);
        let refused = Err((
            crate::ws::PREVIEW_VIEWER_LIMIT,
            crate::ws::PREVIEW_HOST_LIMIT_MESSAGE,
        ));
        assert_eq!(open(&mut peer_b, "b2", "t-2"), refused);
        assert!(PreviewHostSlot::acquire_from(&HOST, MAX_PREVIEW_SUBS_PER_HOST).is_none());
        // Local viewers closing makes room for the peer again.
        drop(local);
        open(&mut peer_b, "b2", "t-2").expect("room after local viewers closed");
    }

    #[test]
    fn replace_unsubscribe_and_stream_end_free_their_slots() {
        static HOST: AtomicUsize = AtomicUsize::new(0);
        let mut viewers = PeerPreviewViewers::with_host_counter(&HOST, MAX_PREVIEW_SUBS_PER_HOST);
        for i in 0..MAX_PREVIEW_SUBS_PER_CONNECTION {
            open(&mut viewers, &format!("s{i}"), "t-1").unwrap();
        }
        // Re-subscribing an existing subId at the cap replaces it without counting twice.
        open(&mut viewers, "s0", "t-2").expect("replace at the cap");
        assert_eq!(HOST.load(Ordering::SeqCst), MAX_PREVIEW_SUBS_PER_CONNECTION);
        assert!(viewers.watches(&ThreadId::new("t-2"), PreviewFrameSurface::Browser));
        // Unsubscribe frees one slot; the last viewer of t-1 reports it for control release.
        assert_eq!(
            viewers.remove("s1"),
            None,
            "t-1 is still watched by s2 and s3"
        );
        assert_eq!(
            HOST.load(Ordering::SeqCst),
            MAX_PREVIEW_SUBS_PER_CONNECTION - 1
        );
        open(&mut viewers, "s-new", "t-3").expect("room after unsubscribe");
        assert!(
            open(&mut viewers, "s-over", "t-3").is_err(),
            "back at the per-connection cap"
        );
        viewers.remove("s2");
        assert_eq!(
            viewers.remove("s3"),
            Some((ThreadId::new("t-1"), PreviewFrameSurface::Browser))
        );
        // The stream's end drops every remaining slot.
        drop(viewers);
        assert_eq!(HOST.load(Ordering::SeqCst), 0);
    }
}
