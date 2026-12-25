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

impl Settle<'_> {
    /// Live log lines were published: every resolved request cancels its held push and is dismissed
    /// on every surface; the phone gets one silent dismiss once no ask is left.
    pub fn resolved(&self, lines: &[LogLine]) {
        let resolved = resolved_request_ids(lines);
        if resolved.is_empty() {
            return;
        }
        let badge = self.gate.badge_hint(PushKind::Dismiss);
        for request in resolved {
            if let Some(doorbell) = self.doorbell {
                doorbell.cancel_request(self.thread, request.as_str());
                if self.open_asks > 0 {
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
        if let Some(doorbell) = self.doorbell {
            doorbell.dismiss(self.thread, self.open_asks);
        }
    }

    /// `mark_read`: held thread pushes are cancelled; when the read mark moved, every surface drops
    /// the thread's non-ask notifications and the phone may get its silent dismiss. `badge` is counted
    /// once for all threads of a batch: reading changes no open ask.
    pub fn read(&self, advanced: bool, badge: &mut Option<Option<u32>>) {
        if let Some(doorbell) = self.doorbell {
            doorbell.cancel_thread_read(self.thread);
        }
        if !advanced {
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
        settle.read(false, &mut None);
        assert!(rx.try_recv().is_err());
        settle.read(true, &mut None);
        let got = rx.try_recv().unwrap();
        assert_eq!(got.reason, NotificationDismissReason::ThreadRead);
        assert_eq!(
            got.thread_open_asks, 1,
            "a read with an ask open keeps the ask"
        );
        assert!(got.request_id.is_none());
    }
}
