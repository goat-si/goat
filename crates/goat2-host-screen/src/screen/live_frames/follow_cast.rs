//! Shows a tab's cast ([CastFeed]) to viewers that asked for >10 fps or local-owner external tabs.
use super::attached::AttachedResolve;
use super::worker::{CaptureKey, GroupedTarget};
use super::*;
use crate::direct_cdp::ops_live::cast::CastPicture;

/// A cast that ended, showed nothing or may not be shown leaves its viewers to polling for this long.
const CAST_RETRY: Duration = Duration::from_secs(5);
const FIRST_PICTURE: Duration = Duration::from_secs(1);
/// How often the watched tab is resolved again: a viewer of the newest tab moves on with it.
const RESOLVE_EVERY: Duration = Duration::from_millis(500);

enum CastResolve {
    Port(ScreenTabRef),
    Attached(ScreenTabRef),
    Private,
    None,
}

impl BrowserLiveFramesHub {
    pub(super) async fn follow_cast(&self, target: &GroupedTarget) {
        if self.show_cast(target).await {
            return;
        }
        let (key, now) = (target.key(), Instant::now());
        let has_attached = self.attached.get().is_some();
        let mut viewers = self.viewers.lock().unwrap_or_else(|e| e.into_inner());
        for entry in viewers
            .values_mut()
            .filter(|entry| entry.key(now, has_attached) == key)
        {
            entry.cast_after = Some(now + CAST_RETRY);
            entry.next_due_at = None;
        }
    }

    fn resolve_for_cast(&self, target: &GroupedTarget) -> CastResolve {
        let wanted = target.tab_id.as_deref();
        let follow_active = target.local_owner && wanted == Some(FOLLOW_ACTIVE_TAB_ID);
        if !follow_active && let Some(tab) = self.port.resolve_live_tab(&target.thread_id, wanted) {
            return CastResolve::Port(tab);
        }
        let Some(attached) = self.attached.get() else {
            return CastResolve::None;
        };
        match attached.resolve(&target.thread_id, wanted, target.local_owner) {
            AttachedResolve::Tab(tab) => CastResolve::Attached(tab),
            AttachedResolve::Private => CastResolve::Private,
            AttachedResolve::None => CastResolve::None,
        }
    }

    /// False when its viewers have to poll, which also answers why there is no picture.
    async fn show_cast(&self, target: &GroupedTarget) -> bool {
        let key = target.key();
        let mut viewers_changed = self.viewers_changed.subscribe();
        let (tab, is_attached) = match self.resolve_for_cast(target) {
            CastResolve::Port(tab) if target.wants_port_cast => (tab, false),
            CastResolve::Port(_) => return false,
            CastResolve::Attached(tab) if target.local_owner => (tab, true),
            CastResolve::Attached(_) => return false,
            CastResolve::Private => {
                self.deliver_unavailable(
                    &target.viewer_ids,
                    PreviewFrameNoPicture::Private,
                    true,
                    Instant::now(),
                );
                return true;
            }
            CastResolve::None => return false,
        };
        let mut feed = if is_attached {
            let Some(attached) = self.attached.get() else {
                return false;
            };
            match attached
                .live_cast(&tab, target.max_width, target.local_owner)
                .await
            {
                Some(feed) => feed,
                None => return false,
            }
        } else {
            match self
                .port
                .live_cast(&target.thread_id, &tab, target.max_width)
                .await
            {
                Some(feed) => feed,
                None => return false,
            }
        };
        let mut asked: Option<(u64, u64)> = None;
        let mut held_at = None;
        // Kept while the gate moves: a view without pictures polls, however often it is asked for anew.
        let mut first_by = None;
        loop {
            match self.resolve_for_cast(target) {
                CastResolve::Port(current) if !is_attached && current == tab => {}
                CastResolve::Attached(current) if is_attached && current == tab => {}
                CastResolve::Private => {
                    self.deliver_unavailable(
                        &target.viewer_ids,
                        PreviewFrameNoPicture::Private,
                        true,
                        Instant::now(),
                    );
                    return true;
                }
                _ => return true,
            }
            // Only pictures drawn after the gate was read may pass it.
            let gate = self.signal.generation();
            let look = match asked {
                Some((generation, look)) if generation == gate => look,
                _ => {
                    let look = feed.look_again();
                    asked = Some((gate, look));
                    look
                }
            };
            let next = match feed.picture().filter(|picture| picture.look >= look) {
                None => {
                    let by = *first_by.get_or_insert(Instant::now() + FIRST_PICTURE);
                    if Instant::now() >= by {
                        return false;
                    }
                    by
                }
                Some(picture)
                    if picture.held
                        && !self.is_human_takeover(&target.thread_id, tab.tab_id.as_str()) =>
                {
                    if held_at.replace(gate) == Some(gate) {
                        return false;
                    }
                    // The browser takes and gives back a tab a moment before or after the hub knows.
                    asked = Some((gate, feed.look_again()));
                    continue;
                }
                Some(picture) => match self.deliver_cast(&key, &picture, gate) {
                    Some((next, is_crowded)) => {
                        first_by = None;
                        feed.set_crowded(is_crowded);
                        next
                    }
                    None => return true,
                },
            };
            tokio::select! {
                lives = feed.changed() => if !lives {
                    return false;
                },
                _ = viewers_changed.changed() => {}
                () = self.signal.notified() => {}
                () = tokio::time::sleep_until(next.min(Instant::now() + RESOLVE_EVERY)) => {}
            }
        }
    }

    /// Hands the picture to each viewer that has not had it and may have one now. Returns when the next one
    /// may and whether no line keeps up, None when nobody is left.
    fn deliver_cast(
        &self,
        key: &CaptureKey,
        picture: &CastPicture,
        gate: u64,
    ) -> Option<(Instant, bool)> {
        let now = Instant::now();
        let has_attached = self.attached.get().is_some();
        let mut event = None;
        let mut next = None;
        let mut is_crowded = true;
        let mut viewers = self.viewers.lock().unwrap_or_else(|e| e.into_inner());
        for entry in viewers
            .values_mut()
            .filter(|entry| entry.key(now, has_attached) == *key)
        {
            is_crowded &= entry.line.is_crowded;
            let due = entry.next_due_at.unwrap_or(now);
            let is_new = entry.cast_shown != Some((picture.id, gate));
            if is_new && due <= now {
                let event = event.get_or_insert_with(|| self.cast_event(picture));
                let paced = Duration::from_millis(
                    entry
                        .watch
                        .ask
                        .cast_interval_ms
                        .unwrap_or(entry.watch.ask.frame_interval_ms)
                        .into(),
                );
                let sent_in =
                    (picture.image.base64.len() / 4 * 3) as f64 / MAX_CAST_BYTES_PER_SEC as f64;
                entry.next_due_at = Some(now + paced.max(Duration::from_secs_f64(sent_in)));
                entry.cast_shown = Some((picture.id, gate));
                entry.last_unavailable = None;
                entry.transient_failure_since = None;
                entry.queue.push_frame(event.clone(), gate);
            }
            let wait = if is_new && due > now {
                due
            } else {
                now + RESOLVE_EVERY
            };
            next = Some(next.map_or(wait, |next: Instant| next.min(wait)));
        }
        next.map(|next| (next, is_crowded))
    }

    fn cast_event(&self, picture: &CastPicture) -> PreviewFrameEvent {
        let image = &picture.image;
        PreviewFrameEvent::Frame {
            seq: self.next_frame_seq.fetch_add(1, Ordering::Relaxed),
            mime: image.mime,
            width: image.width,
            height: image.height,
            viewport_width: Some(picture.viewport.0),
            viewport_height: Some(picture.viewport.1),
            data: image.base64.clone(),
            captured_at: Some(picture.captured_at),
            age_ms: Some(worker::now_millis().saturating_sub(picture.captured_at)),
            cursor: None,
            cursor_state: None,
            window_id: None,
        }
    }
}
