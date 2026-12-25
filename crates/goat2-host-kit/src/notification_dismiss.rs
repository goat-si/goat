//! Cross-device notification dismissal fan-out (N-2).
//!
//! When a pending request resolves or a thread is read on any surface, the host tells every
//! surface to drop the now-stale notification with `HostFrame::NotificationDismissed`. The
//! [DismissHub] is the host-wide broadcast those frames come from; it lives inside the
//! [crate::presence_registry::PresenceRegistry] because the connections that registered client
//! presence are exactly the ones that receive it.

use std::sync::Mutex;

use goat2_contracts::{
    HostFrame, LogEvent, LogLine, NotificationDismissReason, RequestId, ThreadId,
};
use tokio::sync::broadcast;

/// Dismissals kept for a slow connection before it lags (a lagging connection skips the oldest).
pub const DISMISS_CHANNEL_CAPACITY: usize = 2 * goat2_contracts::limits::MARK_READ_MANY_MAX;

/// One dismissal, as sent to every presence-registered connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationDismissal {
    pub sequence: u64,
    pub thread_id: ThreadId,
    pub request_id: Option<RequestId>,
    pub reason: NotificationDismissReason,
    pub thread_open_asks: u32,
    pub badge_count: Option<u32>,
}

impl NotificationDismissal {
    pub fn frame(&self) -> HostFrame {
        HostFrame::NotificationDismissed {
            sequence: self.sequence,
            thread_id: self.thread_id.clone(),
            request_id: self.request_id.clone(),
            reason: self.reason,
            thread_open_asks: self.thread_open_asks,
            badge_count: self.badge_count,
        }
    }
}

/// Host-wide broadcast of [NotificationDismissal]s with a per-run monotonic sequence.
///
/// Sequence allocation and broadcast enqueue share one short lock so concurrent emitters always
/// deliver strictly increasing sequences to subscribers.
#[derive(Debug)]
pub struct DismissHub {
    tx: broadcast::Sender<NotificationDismissal>,
    next: Mutex<u64>,
}

impl Default for DismissHub {
    fn default() -> Self {
        Self {
            tx: broadcast::channel(DISMISS_CHANNEL_CAPACITY).0,
            next: Mutex::new(1),
        }
    }
}

impl DismissHub {
    /// Sends one dismissal to every current subscriber and returns its sequence. Never blocks; with
    /// no subscriber the dismissal is dropped (nobody has a notification to close).
    pub fn emit(
        &self,
        thread_id: &ThreadId,
        request_id: Option<RequestId>,
        reason: NotificationDismissReason,
        thread_open_asks: u32,
        badge_count: Option<u32>,
    ) -> u64 {
        let mut next = self.next.lock().unwrap_or_else(|e| e.into_inner());
        let sequence = *next;
        *next = sequence.saturating_add(1);
        let _ = self.tx.send(NotificationDismissal {
            sequence,
            thread_id: thread_id.clone(),
            request_id,
            reason,
            thread_open_asks,
            badge_count,
        });
        sequence
    }

    /// How many surfaces are reading dismissals now.
    pub fn receiver_count(&self) -> usize {
        self.tx.receiver_count()
    }

    pub fn subscribe(&self) -> broadcast::Receiver<NotificationDismissal> {
        self.tx.subscribe()
    }
}

/// Request ids resolved by these log lines, in order (a request resolves once, so no repeats).
pub fn resolved_request_ids(lines: &[LogLine]) -> Vec<RequestId> {
    lines
        .iter()
        .filter_map(|line| match &line.event {
            LogEvent::RequestResolved(resolved) => Some(resolved.request_id.clone()),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn thread() -> ThreadId {
        serde_json::from_value(serde_json::json!("thr_00000000000000000000000000000001")).unwrap()
    }

    #[test]
    fn emit_reaches_subscribers_with_growing_sequence() {
        let hub = DismissHub::default();
        let mut rx = hub.subscribe();
        let first = hub.emit(
            &thread(),
            None,
            NotificationDismissReason::ThreadRead,
            2,
            Some(5),
        );
        let second = hub.emit(
            &thread(),
            Some(serde_json::from_value(serde_json::json!("req_1")).unwrap()),
            NotificationDismissReason::RequestResolved,
            0,
            None,
        );
        assert!(second > first);
        let a = rx.try_recv().unwrap();
        assert_eq!(a.sequence, first);
        assert_eq!(a.reason, NotificationDismissReason::ThreadRead);
        assert_eq!(a.thread_open_asks, 2);
        let b = rx.try_recv().unwrap();
        let frame = serde_json::to_value(b.frame()).unwrap();
        assert_eq!(frame["type"], "notification_dismissed");
        assert_eq!(frame["requestId"], "req_1");
        assert_eq!(frame["reason"], "request_resolved");
        assert!(frame.get("badgeCount").is_none());
    }

    #[test]
    fn emit_without_subscribers_does_not_fail() {
        let hub = DismissHub::default();
        assert_eq!(
            hub.emit(
                &thread(),
                None,
                NotificationDismissReason::ThreadRead,
                0,
                None
            ),
            1
        );
    }

    #[test]
    fn resolved_request_ids_picks_only_resolutions() {
        let line = |raw: &str| serde_json::from_str::<LogLine>(raw).unwrap();
        let lines = vec![
            line(include_str!(
                "../../goat2-contracts/tests/fixtures/log_line/request_resolved_saved.json"
            )),
            line(include_str!(
                "../../goat2-contracts/tests/fixtures/log_line/run_started.json"
            )),
        ];
        let ids = resolved_request_ids(&lines);
        assert_eq!(ids.len(), 1);
        assert_eq!(ids[0].as_str(), "example");
    }

    #[test]
    fn concurrent_emitters_deliver_strictly_monotonic_sequences() {
        let hub = std::sync::Arc::new(DismissHub::default());
        let mut rx = hub.subscribe();
        let workers = 4usize;
        let per_worker = 32usize;
        let mut handles = Vec::with_capacity(workers);
        for _ in 0..workers {
            let hub = std::sync::Arc::clone(&hub);
            handles.push(std::thread::spawn(move || {
                let thr = thread();
                for _ in 0..per_worker {
                    hub.emit(
                        &thr,
                        None,
                        NotificationDismissReason::ThreadRead,
                        0,
                        Some(0),
                    );
                }
            }));
        }
        for handle in handles {
            handle.join().unwrap();
        }
        let mut seen = Vec::with_capacity(workers * per_worker);
        while let Ok(item) = rx.try_recv() {
            seen.push(item.sequence);
        }
        let expected: Vec<u64> = (1..=(workers * per_worker) as u64).collect();
        assert_eq!(seen, expected);
    }
}
