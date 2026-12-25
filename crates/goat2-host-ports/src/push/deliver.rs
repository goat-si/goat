//! What the push relay still has to be told, one entry per alert a phone can show: the newest alert waiting to go out,
//! or a clear. A failed send waits here and goes out again later, so nothing else has to wait for it.
//!
//! One worker takes from here and sends one thing at a time, so a clear never overtakes its alert.

use super::{doorbell::DoorbellEvent, send::Sent, sign::PushKind};
use goat2_contracts::ThreadId;
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

/// Waits before an unfinished send goes out again, in units of the first backoff (1 s).
const AGAIN_AFTER: [u32; 5] = [5, 15, 45, 120, 300];
/// Replies of one conversation go to phones with keys at most this often, the newest one last (the relay cannot merge
/// what it cannot read).
const REPLY_WINDOW: Duration = Duration::from_secs(3);
const MAX_SLOTS: usize = 1024;
/// A delivered alert older than this gets no clear any more; the badge is right again with the next alert.
const SLOT_TTL: Duration = Duration::from_secs(24 * 60 * 60);

/// Which alert on the phone: a newer one with the same key takes its place.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Key {
    Ask(String, Option<String>),
    /// Replies and results of a conversation.
    Talk(String),
}

impl Key {
    fn of(ev: &DoorbellEvent) -> Self {
        let thread = ev.thread_id.as_str().to_owned();
        if ev.kind == PushKind::NeedsYou || ev.request_id.is_some() {
            Self::Ask(thread, ev.request_id.clone())
        } else {
            Self::Talk(thread)
        }
    }
    fn thread(&self) -> &str {
        match self {
            Self::Ask(thread, _) | Self::Talk(thread) => thread,
        }
    }
}

/// One send.
pub(super) struct Job {
    pub(super) ev: DoorbellEvent,
    due: Instant,
    attempt: usize,
    /// A device took it before; it is counted once.
    counted: bool,
}

impl Job {
    fn new(ev: DoorbellEvent, due: Instant) -> Self {
        Self {
            ev,
            due,
            attempt: 0,
            counted: false,
        }
    }
    fn is_clear(&self) -> bool {
        self.ev.kind == PushKind::Dismiss
    }
    pub(super) fn is_first(&self) -> bool {
        self.attempt == 0
    }
    pub(super) fn is_counted(&self) -> bool {
        self.counted
    }
}

struct Slot {
    next: Option<Job>,
    /// An alert with this key reached a device and was not cleared since.
    reached: bool,
    /// The log position of that alert.
    seq: u64,
    /// It was read while an open ask kept the thread's clear from going out.
    read: bool,
    merge_until: Option<Instant>,
    at: Instant,
}

impl Slot {
    fn alert(&self) -> Option<&Job> {
        self.next.as_ref().filter(|job| !job.is_clear())
    }
}

struct Sending {
    key: Key,
    clear: bool,
    seq: u64,
    enqueued_at: Instant,
    cancelled: bool,
}

/// Whether a read up to a log position covers an alert. One without a position goes by time.
pub(super) fn covers(read: (u64, Instant), seq: u64, enqueued_at: Instant) -> bool {
    if seq == 0 {
        read.1 >= enqueued_at
    } else {
        seq <= read.0
    }
}

#[derive(Default)]
pub(super) struct Outbox {
    slots: HashMap<Key, Slot>,
    sending: Option<Sending>,
}

impl Outbox {
    fn slot(&mut self, key: Key, now: Instant) -> &mut Slot {
        self.slots.entry(key).or_insert_with(|| Slot {
            next: None,
            reached: false,
            seq: 0,
            read: false,
            merge_until: None,
            at: now,
        })
    }

    fn of_thread<'a>(
        &'a mut self,
        thread: &'a str,
    ) -> impl Iterator<Item = (&'a Key, &'a mut Slot)> {
        self.slots
            .iter_mut()
            .filter(move |(key, _)| key.thread() == thread)
    }

    /// An admitted alert: it takes the place of an older one still waiting under its key.
    pub(super) fn alert(&mut self, ev: DoorbellEvent, now: Instant) {
        self.prune(now);
        self.narrow_clear(ev.thread_id.as_str(), now);
        let reply = ev.kind == PushKind::BotReply;
        let slot = self.slot(Key::of(&ev), now);
        let due = slot
            .merge_until
            .filter(|_| reply)
            .map_or(now, |until| until.max(now));
        slot.next = Some(Job::new(ev, due));
        slot.at = now;
    }

    /// A waiting clear of a whole thread would take a newer alert with it: only the answered asks are cleared then.
    fn narrow_clear(&mut self, thread: &str, now: Instant) {
        let Some(talk) = self.slots.get_mut(&Key::Talk(thread.to_owned())) else {
            return;
        };
        if !talk.next.as_ref().is_some_and(Job::is_clear) {
            return;
        }
        talk.next = None;
        talk.read = true;
        self.clear_asks(thread, now);
    }

    fn clear_asks(&mut self, thread: &str, now: Instant) {
        for (key, slot) in self.of_thread(thread) {
            if let Key::Ask(thread, Some(request)) = key
                && slot.reached
                && slot.next.is_none()
            {
                slot.next = Some(Job::new(clear(thread, Some(request)), now));
            }
        }
    }

    /// An ask was answered or withdrawn: its alert does not go out any more. Returns how many were waiting.
    pub(super) fn cancel_request(&mut self, thread: &str, request: &str) -> usize {
        let key = Key::Ask(thread.to_owned(), Some(request.to_owned()));
        if let Some(sending) = &mut self.sending
            && sending.key == key
        {
            sending.cancelled = true;
        }
        self.drop_alert(&key)
    }

    fn drop_alert(&mut self, key: &Key) -> usize {
        let Some(slot) = self.slots.get_mut(key) else {
            return 0;
        };
        usize::from(slot.next.take_if(|job| !job.is_clear()).is_some())
    }

    /// The person read the thread up to a position. Asks stay.
    pub(super) fn cancel_read(&mut self, thread: &str, read: (u64, Instant)) -> usize {
        let key = Key::Talk(thread.to_owned());
        if let Some(sending) = &mut self.sending
            && sending.key == key
            && covers(read, sending.seq, sending.enqueued_at)
        {
            sending.cancelled = true;
        }
        let Some(slot) = self.slots.get_mut(&key) else {
            return 0;
        };
        slot.read |= slot.seq <= read.0;
        if slot
            .alert()
            .is_some_and(|job| covers(read, job.ev.seq, job.ev.enqueued_at))
        {
            return self.drop_alert(&key);
        }
        0
    }

    /// Whether a reply or result nobody read is on a phone or on its way there.
    pub(super) fn has_unread_talk(&self, thread: &str) -> bool {
        let key = Key::Talk(thread.to_owned());
        self.sending
            .as_ref()
            .is_some_and(|s| s.key == key && !s.clear && !s.cancelled)
            || self
                .slots
                .get(&key)
                .is_some_and(|slot| (slot.reached && !slot.read) || slot.alert().is_some())
    }

    /// Clears one ask, for phones with a key. Nothing is sent for an alert that reached nobody.
    pub(super) fn clear_request(&mut self, thread: &str, request: &str, now: Instant) {
        let key = Key::Ask(thread.to_owned(), Some(request.to_owned()));
        let sending = self
            .sending
            .as_ref()
            .is_some_and(|s| s.key == key && !s.clear);
        if let Some(slot) = self.slots.get_mut(&key)
            && (slot.reached || sending)
        {
            slot.next = Some(Job::new(clear(thread, Some(request)), now));
        }
    }

    /// Clears everything a phone shows of a thread, unless a newer alert waits there.
    pub(super) fn clear_thread(&mut self, thread: &str, now: Instant) {
        let sending = self
            .sending
            .as_ref()
            .is_some_and(|s| s.key.thread() == thread && !s.clear);
        let mut shown = sending;
        let mut newer = false;
        for (_, slot) in self.of_thread(thread) {
            shown |= slot.reached;
            newer |= slot.alert().is_some();
        }
        if !shown {
            return;
        }
        if newer {
            self.clear_asks(thread, now);
            return;
        }
        for (_, slot) in self.of_thread(thread) {
            slot.next = None;
        }
        self.slot(Key::Talk(thread.to_owned()), now).next =
            Some(Job::new(clear(thread, None), now));
    }

    fn scope_reached(&self, job: &Job) -> bool {
        let key = Key::of(&job.ev);
        self.slots.iter().any(|(k, slot)| {
            slot.reached
                && if job.ev.request_id.is_some() {
                    *k == key
                } else {
                    k.thread() == key.thread()
                }
        })
    }

    /// The next send that is due: an ask first, then in order.
    pub(super) fn take(&mut self, now: Instant) -> Option<Job> {
        loop {
            let key = self
                .slots
                .iter()
                .filter_map(|(key, slot)| Some((key, slot.next.as_ref()?)))
                .filter(|(_, job)| job.due <= now)
                .min_by_key(|(_, job)| (job.ev.kind != PushKind::NeedsYou, job.due))
                .map(|(key, _)| key.clone())?;
            let job = self.slots.get_mut(&key)?.next.take()?;
            // Its alert reached nobody after all.
            if job.is_clear() && !self.scope_reached(&job) {
                self.forget_idle(now);
                continue;
            }
            self.sending = Some(Sending {
                key,
                clear: job.is_clear(),
                seq: job.ev.seq,
                enqueued_at: job.ev.enqueued_at,
                cancelled: false,
            });
            return Some(job);
        }
    }

    pub(super) fn next_due(&self) -> Option<Instant> {
        self.slots
            .values()
            .filter_map(|slot| Some(slot.next.as_ref()?.due))
            .min()
    }

    /// Whether the alert being sent was read or answered meanwhile.
    pub(super) fn is_cancelled(&self) -> bool {
        self.sending.as_ref().is_some_and(|s| s.cancelled)
    }

    /// A send ended. What did not reach every device waits for its next try, unless it was settled or replaced.
    pub(super) fn finish(
        &mut self,
        mut job: Job,
        sent: Sent,
        merges: bool,
        unit: Duration,
        now: Instant,
    ) {
        let cancelled = self.sending.take().is_some_and(|s| s.cancelled);
        let (key, wide) = (Key::of(&job.ev), job.ev.request_id.is_none());
        let again = AGAIN_AFTER
            .get(job.attempt)
            .filter(|_| sent.again && !cancelled);
        job.attempt += 1;
        job.counted |= sent.ok;
        if let Some(units) = again {
            job.due = now + unit * *units;
        }
        if !job.is_clear() {
            let slot = self.slot(key, now);
            slot.at = now;
            if sent.ok {
                slot.reached = true;
                slot.seq = job.ev.seq;
                slot.read = cancelled;
            }
            if merges {
                let until = now + REPLY_WINDOW;
                slot.merge_until = Some(until);
                if let Some(next) = &mut slot.next
                    && next.ev.kind == PushKind::BotReply
                {
                    next.due = next.due.max(until);
                }
            }
            if again.is_some() && slot.next.is_none() {
                slot.next = Some(job);
            }
        } else if sent.ok {
            for (k, slot) in self.of_thread(key.thread()) {
                if wide || *k == key {
                    slot.reached = false;
                    slot.read = false;
                }
            }
        } else if again.is_some() {
            let thread = key.thread().to_owned();
            if wide
                && self
                    .of_thread(&thread)
                    .any(|(_, slot)| slot.alert().is_some())
            {
                self.slot(key, now).read = true;
                self.clear_asks(&thread, now);
            } else {
                self.slot(key, now).next.get_or_insert(job);
            }
        }
        self.forget_idle(now);
    }

    fn forget_idle(&mut self, now: Instant) {
        self.slots.retain(|_, slot| {
            slot.next.is_some() || slot.reached || slot.merge_until.is_some_and(|until| until > now)
        });
    }

    fn prune(&mut self, now: Instant) {
        if self.slots.len() < MAX_SLOTS {
            return;
        }
        self.slots.retain(|_, slot| {
            slot.next.is_some() || now.saturating_duration_since(slot.at) < SLOT_TTL
        });
        while self.slots.len() >= MAX_SLOTS {
            // One whose alert still waits goes last.
            let Some(oldest) = self
                .slots
                .iter()
                .min_by_key(|(_, slot)| (slot.next.is_some(), slot.at))
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            self.slots.remove(&oldest);
        }
    }
}

fn clear(thread: &str, request: Option<&str>) -> DoorbellEvent {
    let mut ev = DoorbellEvent::new(PushKind::Dismiss, ThreadId::new(thread), None);
    ev.request_id = request.map(str::to_owned);
    ev
}

#[cfg(test)]
#[path = "deliver_tests.rs"]
mod tests;
