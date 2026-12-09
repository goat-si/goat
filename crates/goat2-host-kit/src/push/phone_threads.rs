//! Which threads reached phones, so a silent dismiss follows only real phone alerts (N-2).
//!
//! The doorbell registers an alert under the same lock as its last cancel check
//! ([PhoneThreads::alert_started]); a settle (request resolved or thread read with no open asks)
//! either finds the alert in flight and marks a dismiss pending, or finds it delivered and
//! queues one. A dismiss retires the thread only once the relay accepted it for every device and
//! no newer alert started since it was queued (the generation check).

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

/// Threads remembered at most (oldest idle entry dropped first).
pub const PHONE_THREADS_MAX: usize = 1024;
/// A delivered alert older than this no longer gets a dismiss (the phone badge resyncs on the
/// next alert anyway).
pub const PHONE_THREAD_TTL: Duration = Duration::from_secs(24 * 60 * 60);
/// How long a settle without a phone entry still marks earlier queued alerts stale.
const SETTLED_TTL: Duration = Duration::from_secs(300);
const SETTLED_MAX: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DismissAction {
    None,
    /// Queue one dismiss for the thread, tagged with this generation.
    Enqueue {
        generation: u64,
    },
}

#[derive(Debug, Clone)]
struct PhoneThread {
    delivered: bool,
    in_flight: u32,
    dismiss_pending: bool,
    dismiss_queued: bool,
    generation: u64,
    at: Instant,
}

#[derive(Debug, Default)]
pub struct PhoneThreads {
    threads: HashMap<String, PhoneThread>,
    settled_at: HashMap<String, Instant>,
}

impl PhoneThreads {
    /// An alert for `thread` (queued at `enqueued_at`) is about to be sent. Returns its generation,
    /// or `None` when the thread settled after the alert was queued (the alert is stale: skip it).
    /// A new alert supersedes a pending or queued dismiss: the caller drops a queued one.
    pub fn alert_started(
        &mut self,
        thread: &str,
        enqueued_at: Instant,
        now: Instant,
    ) -> Option<u64> {
        if self
            .settled_at
            .get(thread)
            .is_some_and(|at| *at >= enqueued_at)
        {
            return None;
        }
        self.prune(now);
        let entry = self
            .threads
            .entry(thread.to_owned())
            .or_insert_with(|| PhoneThread {
                delivered: false,
                in_flight: 0,
                dismiss_pending: false,
                dismiss_queued: false,
                generation: 0,
                at: now,
            });
        entry.in_flight += 1;
        entry.generation += 1;
        entry.dismiss_pending = false;
        entry.dismiss_queued = false;
        entry.at = now;
        Some(entry.generation)
    }

    /// The alert's send ended (`delivered` = the relay accepted it).
    pub fn alert_finished(&mut self, thread: &str, delivered: bool, now: Instant) -> DismissAction {
        let Some(entry) = self.threads.get_mut(thread) else {
            return DismissAction::None;
        };
        entry.in_flight = entry.in_flight.saturating_sub(1);
        entry.delivered |= delivered;
        entry.at = now;
        if !entry.delivered && entry.in_flight == 0 {
            self.threads.remove(thread);
            return DismissAction::None;
        }
        Self::try_queue(entry)
    }

    /// The thread settled with `open_asks` still open (request resolved or thread read).
    pub fn settled(&mut self, thread: &str, open_asks: u32, now: Instant) -> DismissAction {
        if open_asks > 0 {
            return DismissAction::None;
        }
        if self.settled_at.len() >= SETTLED_MAX {
            self.settled_at
                .retain(|_, at| now.saturating_duration_since(*at) < SETTLED_TTL);
            if self.settled_at.len() >= SETTLED_MAX {
                self.settled_at.clear();
            }
        }
        self.settled_at.insert(thread.to_owned(), now);
        let Some(entry) = self.threads.get_mut(thread) else {
            return DismissAction::None;
        };
        entry.dismiss_pending = true;
        Self::try_queue(entry)
    }

    /// A dismiss queued for `generation` ended; `accepted` = the relay took it for every device.
    pub fn dismiss_finished(&mut self, thread: &str, generation: u64, accepted: bool) {
        let Some(entry) = self.threads.get_mut(thread) else {
            return;
        };
        if entry.generation != generation {
            return;
        }
        entry.dismiss_queued = false;
        if accepted && entry.in_flight == 0 {
            self.threads.remove(thread);
        }
    }

    pub fn len(&self) -> usize {
        self.threads.len()
    }

    pub fn is_empty(&self) -> bool {
        self.threads.is_empty()
    }

    fn try_queue(entry: &mut PhoneThread) -> DismissAction {
        if entry.dismiss_pending && entry.delivered && entry.in_flight == 0 && !entry.dismiss_queued
        {
            entry.dismiss_queued = true;
            DismissAction::Enqueue {
                generation: entry.generation,
            }
        } else {
            DismissAction::None
        }
    }

    fn prune(&mut self, now: Instant) {
        if self.threads.len() < PHONE_THREADS_MAX {
            return;
        }
        self.threads.retain(|_, t| {
            t.in_flight > 0 || now.saturating_duration_since(t.at) < PHONE_THREAD_TTL
        });
        while self.threads.len() >= PHONE_THREADS_MAX {
            let Some(oldest) = self
                .threads
                .iter()
                .filter(|(_, t)| t.in_flight == 0)
                .min_by_key(|(_, t)| t.at)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            self.threads.remove(&oldest);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_phone_alert_means_no_dismiss() {
        let mut p = PhoneThreads::default();
        assert_eq!(p.settled("t", 0, Instant::now()), DismissAction::None);
    }

    #[test]
    fn delivered_alert_then_settle_queues_one_dismiss() {
        let mut p = PhoneThreads::default();
        let t0 = Instant::now();
        let generation = p.alert_started("t", t0, t0).unwrap();
        assert_eq!(p.alert_finished("t", true, t0), DismissAction::None);
        assert_eq!(
            p.settled("t", 2, t0),
            DismissAction::None,
            "open asks keep it"
        );
        assert_eq!(p.settled("t", 0, t0), DismissAction::Enqueue { generation });
        assert_eq!(p.settled("t", 0, t0), DismissAction::None, "queued once");
        p.dismiss_finished("t", generation, true);
        assert!(p.is_empty());
        assert_eq!(
            p.settled("t", 0, t0),
            DismissAction::None,
            "one dismiss per alert"
        );
    }

    #[test]
    fn settle_during_in_flight_send_dismisses_after_delivery() {
        let mut p = PhoneThreads::default();
        let t0 = Instant::now();
        let generation = p.alert_started("t", t0, t0).unwrap();
        assert_eq!(p.settled("t", 0, t0), DismissAction::None);
        assert_eq!(
            p.alert_finished("t", true, t0),
            DismissAction::Enqueue { generation }
        );
    }

    #[test]
    fn settle_before_send_marks_queued_alert_stale() {
        let mut p = PhoneThreads::default();
        let queued = Instant::now();
        let later = queued + Duration::from_millis(5);
        p.settled("t", 0, later);
        assert_eq!(p.alert_started("t", queued, later), None);
        let newer = later + Duration::from_millis(5);
        assert!(p.alert_started("t", newer, newer).is_some());
    }

    #[test]
    fn rejected_dismiss_stays_pending_and_newer_alert_is_not_retired_by_old_dismiss() {
        let mut p = PhoneThreads::default();
        let t0 = Instant::now();
        let g1 = p.alert_started("t", t0, t0).unwrap();
        p.alert_finished("t", true, t0);
        assert_eq!(
            p.settled("t", 0, t0),
            DismissAction::Enqueue { generation: g1 }
        );
        p.dismiss_finished("t", g1, false);
        assert_eq!(p.len(), 1, "kept for a retry");
        assert_eq!(
            p.settled("t", 0, t0),
            DismissAction::Enqueue { generation: g1 }
        );
        // A newer alert starts before the old dismiss finishes: the old one must not retire it.
        let t1 = t0 + Duration::from_millis(1);
        let g2 = p.alert_started("t", t1, t1).unwrap();
        p.dismiss_finished("t", g1, true);
        assert_eq!(p.len(), 1);
        p.alert_finished("t", true, t1);
        assert_eq!(
            p.settled("t", 0, t1),
            DismissAction::Enqueue { generation: g2 }
        );
    }

    #[test]
    fn failed_alert_forgets_the_thread() {
        let mut p = PhoneThreads::default();
        let t0 = Instant::now();
        p.alert_started("t", t0, t0).unwrap();
        p.alert_finished("t", false, t0);
        assert!(p.is_empty());
    }
}
