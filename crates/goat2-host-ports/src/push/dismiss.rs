//! Settling notifications across surfaces (N-2): one place that turns "a request resolved" or "the
//! person read a thread" into the held-push cancel, the `notification_dismissed` frame for every
//! presence-registered surface and the silent phone dismiss.

use super::{
    doorbell::{Doorbell, OutputGate},
    sign::PushKind,
};
use goat2_contracts::{LogLine, NotificationDismissReason, ThreadId};
use goat2_host_kit::notification_dismiss::{DismissHub, resolved_request_ids};

/// What the host knows about a thread right after the change that settled it.
pub struct Settle<'a> {
    pub hub: &'a DismissHub,
    pub doorbell: Option<&'a Doorbell>,
    pub gate: &'a dyn OutputGate,
    pub thread: &'a ThreadId,
    /// The thread's open asks after the change.
    pub open_asks: u32,
}

/// One thread's read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThreadRead {
    /// The log position it was read up to.
    pub seq: u64,
    /// A person was there; false for a window that marks its thread read by itself and for the host's own marks.
    pub attended: bool,
    /// The stored mark moved.
    pub advanced: bool,
}

#[cfg(test)]
impl ThreadRead {
    pub(super) fn new(seq: u64, attended: bool, advanced: bool) -> Self {
        Self {
            seq,
            attended,
            advanced,
        }
    }
}

impl Settle<'_> {
    /// Live log lines were published: every resolved request cancels its held push and is dismissed on every surface.
    /// Phones drop that ask alone while others are open or a reply waits unread, else everything of the thread.
    pub fn resolved(&self, lines: &[LogLine]) {
        let resolved = resolved_request_ids(lines);
        if resolved.is_empty() {
            return;
        }
        let badge = self.gate.badge_hint(PushKind::Dismiss);
        let alone = self.open_asks > 0
            || self
                .doorbell
                .is_some_and(|d| d.has_unread_talk(self.thread));
        for request in resolved {
            if let Some(doorbell) = self.doorbell {
                doorbell.cancel_request(self.thread, request.as_str());
                if alone {
                    doorbell.clear_request(self.thread, request.as_str());
                }
            }
            self.hub.emit(
                self.thread,
                Some(request),
                NotificationDismissReason::RequestResolved,
                self.open_asks,
                badge,
            );
        }
        if let Some(doorbell) = self.doorbell.filter(|_| !alone) {
            doorbell.dismiss(self.thread, self.open_asks);
        }
    }

    /// `mark_read` up to a log position. Only a person's own read (attended) concerns notifications: it cancels the
    /// thread's held pushes up to there, and every surface and phone drops the thread's non-ask notifications, unless
    /// a newer one is out. An open window that marks its thread read by itself moves the mark and nothing else, so the
    /// next attended read clears the phone even at the same position. badge is counted once for all threads of a
    /// batch: reading changes no open ask.
    pub fn read(&self, read: &ThreadRead, badge: &mut Option<Option<u32>>) {
        let ThreadRead {
            seq,
            attended,
            advanced,
        } = *read;
        if !attended {
            return;
        }
        let mut alerted = None;
        if let Some(doorbell) = self.doorbell {
            doorbell.cancel_thread_read(self.thread, seq);
            alerted = doorbell.alerted_up_to(self.thread);
        }
        if alerted.is_some_and(|newest| newest > seq) || !(advanced || alerted.is_some()) {
            return;
        }
        self.hub.emit(
            self.thread,
            None,
            NotificationDismissReason::ThreadRead,
            self.open_asks,
            *badge.get_or_insert_with(|| self.gate.badge_hint(PushKind::Dismiss)),
        );
        if let Some(doorbell) = self.doorbell {
            doorbell.dismiss(self.thread, self.open_asks);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::future::BoxFuture;

    struct Badge(u32);
    impl OutputGate for Badge {
        fn allowed<'a>(&'a self, _: &'a ThreadId) -> BoxFuture<'a, bool> {
            Box::pin(async { true })
        }
        fn badge_hint(&self, _: PushKind) -> Option<u32> {
            Some(self.0)
        }
    }

    fn line(raw: &str) -> LogLine {
        serde_json::from_str(raw).unwrap()
    }

    #[test]
    fn resolved_lines_emit_one_dismissal_per_request() {
        let hub = DismissHub::default();
        let mut rx = hub.subscribe();
        let thread = ThreadId::new("thr_1");
        let settle = Settle {
            hub: &hub,
            doorbell: None,
            gate: &Badge(4),
            thread: &thread,
            open_asks: 0,
        };
        settle.resolved(&[line(include_str!(
            "../../../goat2-contracts/tests/fixtures/log_line/run_started.json"
        ))]);
        assert!(rx.try_recv().is_err(), "no resolution, no dismissal");
        settle.resolved(&[line(include_str!(
            "../../../goat2-contracts/tests/fixtures/log_line/request_resolved_saved.json"
        ))]);
        let got = rx.try_recv().unwrap();
        assert_eq!(got.reason, NotificationDismissReason::RequestResolved);
        assert_eq!(got.request_id.unwrap().as_str(), "example");
        assert_eq!(got.badge_count, Some(4));
        assert_eq!(got.thread_open_asks, 0);
    }

    #[test]
    fn read_dismisses_only_when_the_mark_moved() {
        let hub = DismissHub::default();
        let mut rx = hub.subscribe();
        let thread = ThreadId::new("thr_1");
        let settle = Settle {
            hub: &hub,
            doorbell: Some(&Doorbell::disabled()),
            gate: &Badge(1),
            thread: &thread,
            open_asks: 1,
        };
        settle.read(&ThreadRead::new(5, true, false), &mut None);
        assert!(rx.try_recv().is_err());
        settle.read(&ThreadRead::new(5, false, true), &mut None);
        assert!(
            rx.try_recv().is_err(),
            "a window that marks itself read clears nothing"
        );
        settle.read(&ThreadRead::new(5, true, true), &mut None);
        let got = rx.try_recv().unwrap();
        assert_eq!(got.reason, NotificationDismissReason::ThreadRead);
        assert_eq!(
            got.thread_open_asks, 1,
            "a read with an ask open keeps the ask"
        );
        assert!(got.request_id.is_none());
    }
}
