//! Ordered resize writes and core-reported grid changes.
use super::super::{client, frame};
use super::{Attached, AttachedState, GridChange, TerminalCursor, TerminalError, TerminalEvent};
use std::sync::Arc;
use tokio::sync::broadcast;

impl AttachedState {
    /// The core has this grid now: tells every subscription once, under the state lock, so a
    /// [`super::Subscription::grid`] and the events after it never disagree. Output already buffered was
    /// written under the old grid; the event says where the new one starts.
    pub(super) fn applied(
        &mut self,
        events: &broadcast::Sender<TerminalEvent>,
        (cols, rows): (u16, u16),
        leads: Option<bool>,
    ) {
        if self.size != (cols, rows) || self.leads != leads {
            self.leads = leads;
            self.size = (cols, rows);
            self.size_seq += 1;
            let _ = events.send(TerminalEvent::Resized(self.grid_now()));
        }
    }

    pub(super) fn grid_now(&self) -> GridChange {
        GridChange {
            cols: self.size.0,
            rows: self.size.1,
            leads: self.leads,
            seq: self.size_seq,
            at: TerminalCursor {
                epoch: self.epoch,
                position: self.history.position(),
            },
        }
    }

    /// Whether a resize to this grid has nothing to do: nothing is queued and the core has it, or
    /// the newest write still queued is this grid and nothing can drop it (the writer keeps order,
    /// so the core ends there). A guarded write may be dropped without a word, so it never settles
    /// a later request.
    pub(super) fn settled_at(&self, grid: (u16, u16)) -> bool {
        match self.queued.back() {
            None => self.size == grid,
            Some(&(_, last, sure)) => sure && last == grid,
        }
    }

    /// Registers a resize write as queued; its [`QueuedResize`] removes it again.
    pub(super) fn queue_resize(&mut self, grid: (u16, u16), sure: bool) -> u64 {
        self.next_queued += 1;
        self.queued.push_back((self.next_queued, grid, sure));
        self.next_queued
    }

    pub(super) fn unqueue_resize(&mut self, id: u64) {
        self.queued.retain(|&(queued, ..)| queued != id);
    }
}

/// Writes a resize to the core unless it has nothing to do ([`AttachedState::settled_at`]). The
/// legacy grid changes once the frame is written. Modern cores confirm via SIZE_CONTROL. Registration
/// and enqueue happen under `resize_order`, so the queued list keeps the writer's order; the
/// entry leaves however the frame ends (written, refused by a guard or deadline, dropped with a
/// closed connection, or this future cancelled while waiting for room).
pub(super) async fn queue_resize_frame(
    attached: Arc<Attached>,
    (cols, rows): (u16, u16),
    allow: Option<client::FrameGuard>,
) -> Result<(), TerminalError> {
    let _order = attached.resize_order.lock().await;
    // Even a matching grid can be a takeover or a return to the old grid
    // before the previous write's SIZE_CONTROL report has arrived. Only
    // core reports commit grid and leadership on a negotiated attach.
    if attached.size_control {
        attached
            .client
            .send_frame_guarded(
                attached.channel,
                frame::RESIZE,
                &frame::resize_payload(cols, rows),
                allow,
            )
            .await?;
        return Ok(());
    }
    // Inside a gated call the client adds a deadline guard, so even an unguarded write may drop.
    let sure = allow.is_none() && goat2_engine_api::brain_deadline::call_brain_deadline().is_none();
    let id = {
        let mut state = attached
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // With no external notifications our cached size can be stale indefinitely.
        if state.leads.is_none() && attached.resize_notifications && state.settled_at((cols, rows))
        {
            return Ok(());
        }
        state.queue_resize((cols, rows), sure)
    };
    let queued = QueuedResize(attached.clone(), id);
    let on_sent: client::FrameCommit = Box::new(move || {
        let queued = queued;
        let mut state = queued
            .0
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // A SIZE_CONTROL report is authoritative even if the reply omitted its flag.
        if state.leads.is_none() {
            state.applied(&queued.0.events, (cols, rows), None);
        }
    });
    attached
        .client
        .send_frame_guarded_with_commit(
            attached.channel,
            frame::RESIZE,
            &frame::resize_payload(cols, rows),
            allow,
            Some(on_sent),
        )
        .await?;
    Ok(())
}

/// One resize write still queued, owned by its commit closure: dropped once the frame is written
/// (after the commit) or dropped unwritten (guard refused, connection closed, the caller's future
/// cancelled while waiting for room in the writer's queue).
struct QueuedResize(Arc<Attached>, u64);

impl Drop for QueuedResize {
    fn drop(&mut self) {
        self.0
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .unqueue_resize(self.1);
    }
}
