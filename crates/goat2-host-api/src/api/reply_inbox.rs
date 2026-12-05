//! The per-caller reply inbox (docs/lanes/goat2_mcp_reply_delivery.md S3): an outside MCP client that
//! sends to a thread and goes away fetches the replies it missed later with `thread.replies_inbox`.
//! Keyed by the caller identity the host derives from the client's token (`client:<tokenId>`), never
//! by a string the caller chooses; kept in memory with a short time to live and fixed bounds, read by
//! cursor so a read changes nothing.
//!
//! Delivery ids are `<epoch>-<n>`: `epoch` is chosen when the host starts and `n` comes from one
//! counter shared by every caller, so an id is never given twice in one host run (an inbox that empties
//! and comes back keeps counting up) and an id from before a restart is recognised as such: the read
//! starts over and says `missed`.

use std::collections::{HashMap, VecDeque};

use goat2_contracts::{InputId, ThreadId, ThreadRepliesInbox, ThreadReplyDelivery};

/// How long a pending watch and a delivery live.
pub const REPLY_INBOX_TTL_MS: u64 = 60 * 60 * 1000;
/// Watches one caller may have pending; a send past it is not watched.
pub const REPLY_INBOX_MAX_PENDING: usize = 64;
/// Deliveries one caller keeps; a new one past it evicts the oldest.
pub const REPLY_INBOX_MAX_DELIVERIES: usize = 200;
/// Callers with an inbox at once; a new caller past it is not watched.
pub const REPLY_INBOX_MAX_CALLERS: usize = 1024;
/// Most deliveries one read returns.
pub const REPLY_INBOX_MAX_READ: usize = 100;

#[derive(Debug, Default)]
struct CallerInbox {
    /// Watches registered and not delivered yet: (thread, input, expires at).
    pending: Vec<(ThreadId, InputId, u64)>,
    /// (delivery, its number, expires at), oldest first.
    deliveries: VecDeque<(ThreadReplyDelivery, u64, u64)>,
    /// The highest delivery number dropped (by the bound or by expiry) before it was read.
    dropped_through: u64,
    /// An inbox with nothing left is kept until then so a reader behind [Self::dropped_through]
    /// is still told it missed something.
    remember_until: u64,
}

impl CallerInbox {
    fn is_empty(&self) -> bool {
        self.pending.is_empty() && self.deliveries.is_empty()
    }
}

/// All callers' inboxes. Times are milliseconds on one monotonic clock the caller passes in.
#[derive(Debug)]
pub struct ReplyInbox {
    epoch: String,
    /// The last delivery number given, to any caller.
    last: u64,
    callers: HashMap<String, CallerInbox>,
    /// The highest [CallerInbox::dropped_through] of an emptied inbox evicted to make room for a
    /// new caller: a cursor behind it may have missed something.
    forgotten_through: u64,
}

/// Why a send was not watched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InboxFull {
    /// This caller has [REPLY_INBOX_MAX_PENDING] watches.
    Pending,
    /// [REPLY_INBOX_MAX_CALLERS] callers have inboxes.
    Callers,
}

/// Where a watch request left the input (so a retried send reports it and never watches twice).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InboxWatch {
    /// Newly watched: the caller starts the wait that files the reply.
    Started,
    /// Already watched by an earlier send of the same message.
    Watching,
    /// Its reply is already in the inbox.
    Delivered,
}

/// A cursor this host did not give out in any run: not `<epoch>-<n>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BadCursor;

impl ReplyInbox {
    /// `epoch` names this host run in every delivery id; a new one is chosen at each start.
    pub fn new(epoch: impl Into<String>) -> Self {
        Self {
            epoch: epoch.into(),
            last: 0,
            callers: HashMap::new(),
            forgotten_through: 0,
        }
    }

    fn id(&self, n: u64) -> String {
        format!("{}-{n}", self.epoch)
    }

    /// Registers a watch for `input` on `thread`; refused past the bounds. Asking again for an
    /// input already watched or delivered changes nothing and says which.
    pub fn watch(
        &mut self,
        caller: &str,
        thread: &ThreadId,
        input: &InputId,
        now: u64,
    ) -> Result<InboxWatch, InboxFull> {
        self.prune(now);
        if let Some(inbox) = self.callers.get(caller) {
            if inbox
                .pending
                .iter()
                .any(|(t, i, _)| t == thread && i == input)
            {
                return Ok(InboxWatch::Watching);
            }
            if inbox
                .deliveries
                .iter()
                .any(|(d, _, _)| &d.thread_id == thread && &d.in_reply_to_input_id == input)
            {
                return Ok(InboxWatch::Delivered);
            }
        } else if self.callers.len() >= REPLY_INBOX_MAX_CALLERS && !self.evict_emptied() {
            return Err(InboxFull::Callers);
        }
        let inbox = self.callers.entry(caller.to_owned()).or_default();
        if inbox.pending.len() >= REPLY_INBOX_MAX_PENDING {
            return Err(InboxFull::Pending);
        }
        inbox
            .pending
            .push((thread.clone(), input.clone(), now + REPLY_INBOX_TTL_MS));
        Ok(InboxWatch::Started)
    }

    /// Makes room for a new caller by dropping the emptied inbox remembered the shortest; false
    /// when every inbox still holds something.
    fn evict_emptied(&mut self) -> bool {
        let Some(caller) = self
            .callers
            .iter()
            .filter(|(_, inbox)| inbox.is_empty())
            .min_by_key(|(_, inbox)| inbox.remember_until)
            .map(|(caller, _)| caller.clone())
        else {
            return false;
        };
        if let Some(gone) = self.callers.remove(&caller) {
            self.forgotten_through = self.forgotten_through.max(gone.dropped_through);
        }
        true
    }

    /// Files the reply to a watched input: the watch ends and a delivery with the next id is kept
    /// (the oldest is evicted past [REPLY_INBOX_MAX_DELIVERIES]). A watch that expired or was never
    /// registered files nothing.
    pub fn deliver(&mut self, caller: &str, mut delivery: ThreadReplyDelivery, now: u64) -> bool {
        self.prune(now);
        let Some(inbox) = self.callers.get_mut(caller) else {
            return false;
        };
        let Some(at) = inbox.pending.iter().position(|(thread, input, _)| {
            thread == &delivery.thread_id && input == &delivery.in_reply_to_input_id
        }) else {
            return false;
        };
        inbox.pending.remove(at);
        self.last += 1;
        let n = self.last;
        delivery.delivery_id = format!("{}-{n}", self.epoch);
        if inbox.deliveries.len() >= REPLY_INBOX_MAX_DELIVERIES
            && let Some((_, evicted, _)) = inbox.deliveries.pop_front()
        {
            inbox.dropped_through = evicted;
            inbox.remember_until = now + REPLY_INBOX_TTL_MS;
        }
        inbox
            .deliveries
            .push_back((delivery, n, now + REPLY_INBOX_TTL_MS));
        true
    }

    /// Ends a watch without a delivery (its wait gave up).
    pub fn forget(&mut self, caller: &str, thread: &ThreadId, input: &InputId) {
        if let Some(inbox) = self.callers.get_mut(caller) {
            inbox
                .pending
                .retain(|(t, i, _)| !(t == thread && i == input));
        }
    }

    /// Deliveries after `after` (a delivery id; absent: from the start), oldest first, at most
    /// `limit` and [REPLY_INBOX_MAX_READ]; a read changes nothing. `missed` says a delivery after the
    /// cursor was dropped unread (by the bound or by expiry), or the cursor is from before this
    /// host started (whatever it had then is gone; the read starts over).
    pub fn read(
        &mut self,
        caller: &str,
        after: Option<&str>,
        limit: usize,
        now: u64,
    ) -> Result<ThreadRepliesInbox, BadCursor> {
        self.prune(now);
        let given = after.is_some();
        let (after, restarted) = match after {
            None => (0, false),
            Some(cursor) => {
                let (epoch, n) = cursor.rsplit_once('-').ok_or(BadCursor)?;
                let n: u64 = n.parse().map_err(|_| BadCursor)?;
                if epoch.is_empty() {
                    return Err(BadCursor);
                }
                if epoch == self.epoch {
                    (n, false)
                } else {
                    (0, true)
                }
            }
        };
        // Only a cursor of this run can be behind a forgotten inbox; from the start, only this
        // caller's own drops count.
        let forgotten = if given && !restarted {
            self.forgotten_through
        } else {
            0
        };
        let inbox = self.callers.get(caller);
        let dropped = inbox.map_or(0, |i| i.dropped_through).max(forgotten);
        let read: Vec<(&ThreadReplyDelivery, u64)> = inbox
            .into_iter()
            .flat_map(|i| i.deliveries.iter())
            .filter(|(_, n, _)| *n > after)
            .take(limit.clamp(1, REPLY_INBOX_MAX_READ))
            .map(|(d, n, _)| (d, *n))
            .collect();
        let next = read.last().map_or(after, |(_, n)| *n);
        Ok(ThreadRepliesInbox {
            deliveries: read.into_iter().map(|(d, _)| d.clone()).collect(),
            next_after_delivery_id: self.id(next),
            pending: inbox.map_or(0, |i| i.pending.len() as u32),
            missed: (restarted || dropped > after).then_some(true),
        })
    }

    /// Drops expired watches and deliveries (an expired delivery counts as dropped unread), and
    /// emptied inboxes once nobody behind them needs telling.
    fn prune(&mut self, now: u64) {
        self.callers.retain(|_, inbox| {
            inbox.pending.retain(|(_, _, expires)| *expires > now);
            while let Some((_, n, expires)) = inbox.deliveries.front()
                && *expires <= now
            {
                inbox.dropped_through = *n;
                inbox.remember_until = *expires + REPLY_INBOX_TTL_MS;
                inbox.deliveries.pop_front();
            }
            !inbox.is_empty() || inbox.remember_until > now
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::ThreadReplyOutcome;

    fn delivery(thread: &str, input: &str) -> ThreadReplyDelivery {
        ThreadReplyDelivery {
            delivery_id: String::new(),
            thread_id: ThreadId::new(thread),
            in_reply_to_input_id: InputId::new(input),
            outcome: ThreadReplyOutcome::Replied,
            run_id: None,
            reply_seq: Some(7),
            summary: format!("answer to {input}"),
        }
    }

    fn read(
        inbox: &mut ReplyInbox,
        caller: &str,
        after: Option<&str>,
        now: u64,
    ) -> ThreadRepliesInbox {
        inbox.read(caller, after, 50, now).unwrap()
    }

    #[test]
    fn deliveries_go_to_their_own_caller_and_are_read_by_cursor() {
        let mut inbox = ReplyInbox::new("e1");
        let t = ThreadId::new("t");
        inbox.watch("client:a", &t, &InputId::new("i1"), 0).unwrap();
        inbox.watch("client:a", &t, &InputId::new("i2"), 0).unwrap();
        inbox.watch("client:b", &t, &InputId::new("i3"), 0).unwrap();
        // A delivery for an input this caller did not send files nothing.
        assert!(!inbox.deliver("client:a", delivery("t", "i3"), 1));
        assert!(inbox.deliver("client:a", delivery("t", "i1"), 1));
        assert!(inbox.deliver("client:b", delivery("t", "i3"), 1));
        let a = read(&mut inbox, "client:a", None, 2);
        assert_eq!(a.deliveries.len(), 1);
        assert_eq!(a.deliveries[0].summary, "answer to i1");
        assert_eq!(a.deliveries[0].delivery_id, "e1-1");
        assert_eq!(
            (a.next_after_delivery_id.as_str(), a.pending, a.missed),
            ("e1-1", 1, None)
        );
        // Reading again with the cursor returns nothing new; a read changed nothing.
        let cursor = a.next_after_delivery_id;
        let again = read(&mut inbox, "client:a", Some(&cursor), 3);
        assert!(again.deliveries.is_empty());
        assert_eq!(again.next_after_delivery_id, cursor);
        assert_eq!(read(&mut inbox, "client:a", None, 3).deliveries.len(), 1);
        // Ids come from one counter: b's delivery is the second given.
        let b = read(&mut inbox, "client:b", None, 3);
        assert_eq!(b.deliveries[0].summary, "answer to i3");
        assert_eq!(b.deliveries[0].delivery_id, "e1-2");
        let c = read(&mut inbox, "client:c", Some("e1-5"), 3);
        assert_eq!(
            (c.next_after_delivery_id.as_str(), c.missed),
            ("e1-5", None)
        );
    }

    /// A caller whose inbox emptied (everything expired) and was dropped keeps getting ids above
    /// any cursor it holds: ids never restart, so a reconnecting client misses nothing.
    #[test]
    fn delivery_ids_never_restart_after_an_inbox_empties() {
        let mut inbox = ReplyInbox::new("e1");
        let t = ThreadId::new("t");
        inbox.watch("client:a", &t, &InputId::new("i1"), 0).unwrap();
        assert!(inbox.deliver("client:a", delivery("t", "i1"), 0));
        let first = read(&mut inbox, "client:a", None, 1);
        let cursor = first.next_after_delivery_id;
        assert_eq!(first.deliveries.len(), 1);
        // Everything expires, and the remembered empty inbox goes too.
        let later = 3 * REPLY_INBOX_TTL_MS;
        let gone = read(&mut inbox, "client:a", Some(&cursor), later);
        assert!(gone.deliveries.is_empty());
        assert_eq!(gone.missed, None, "the expired delivery had been read");
        inbox
            .watch("client:a", &t, &InputId::new("i2"), later)
            .unwrap();
        assert!(inbox.deliver("client:a", delivery("t", "i2"), later));
        let next = read(&mut inbox, "client:a", Some(&cursor), later + 1);
        assert_eq!(
            next.deliveries.len(),
            1,
            "a new reply hidden behind an old cursor"
        );
        assert_eq!(next.deliveries[0].delivery_id, "e1-2");
        assert_eq!(next.missed, None);
    }

    /// After a host restart (a new epoch) an old cursor is not compared with new numbers: the read
    /// starts over and says the old run's deliveries may be gone.
    #[test]
    fn a_cursor_from_before_a_restart_starts_over_and_says_missed() {
        let t = ThreadId::new("t");
        let mut before = ReplyInbox::new("old");
        for i in ["i1", "i2", "i3"] {
            before.watch("client:a", &t, &InputId::new(i), 0).unwrap();
            assert!(before.deliver("client:a", delivery("t", i), 0));
        }
        let cursor = read(&mut before, "client:a", None, 1).next_after_delivery_id;
        assert_eq!(cursor, "old-3");
        let mut after = ReplyInbox::new("new");
        after.watch("client:a", &t, &InputId::new("i4"), 0).unwrap();
        assert!(after.deliver("client:a", delivery("t", "i4"), 0));
        let r = read(&mut after, "client:a", Some(&cursor), 1);
        assert_eq!(r.deliveries.len(), 1);
        assert_eq!(r.deliveries[0].delivery_id, "new-1");
        assert_eq!(
            (r.next_after_delivery_id.as_str(), r.missed),
            ("new-1", Some(true))
        );
        // From the new cursor on, nothing more is missed.
        assert_eq!(read(&mut after, "client:a", Some("new-1"), 1).missed, None);
        // Not one of this host's ids at all.
        for bad in ["12", "-3", "new-x", "new-"] {
            assert_eq!(
                after.read("client:a", Some(bad), 10, 1),
                Err(BadCursor),
                "{bad}"
            );
        }
    }

    /// A delivery that expires before its caller read it is reported like one evicted by the bound,
    /// also after the caller's inbox emptied.
    #[test]
    fn an_unread_expired_delivery_is_missed() {
        let mut inbox = ReplyInbox::new("e");
        let t = ThreadId::new("t");
        inbox.watch("client:a", &t, &InputId::new("i1"), 0).unwrap();
        let cursor = read(&mut inbox, "client:a", None, 0).next_after_delivery_id;
        assert_eq!(cursor, "e-0");
        assert!(inbox.deliver("client:a", delivery("t", "i1"), 1));
        let late = 1 + REPLY_INBOX_TTL_MS + 5;
        let r = read(&mut inbox, "client:a", Some(&cursor), late);
        assert!(r.deliveries.is_empty());
        assert_eq!(r.missed, Some(true));
        // A reader that had read it is not told.
        assert_eq!(read(&mut inbox, "client:a", Some("e-1"), late).missed, None);
    }

    /// A retried send asks to watch the same input again: it is watched once and delivered once.
    #[test]
    fn watching_the_same_input_again_changes_nothing() {
        let mut inbox = ReplyInbox::new("e");
        let t = ThreadId::new("t");
        let i = InputId::new("i1");
        assert_eq!(inbox.watch("client:a", &t, &i, 0), Ok(InboxWatch::Started));
        assert_eq!(inbox.watch("client:a", &t, &i, 1), Ok(InboxWatch::Watching));
        assert_eq!(read(&mut inbox, "client:a", None, 1).pending, 1);
        assert!(inbox.deliver("client:a", delivery("t", "i1"), 2));
        assert!(!inbox.deliver("client:a", delivery("t", "i1"), 2));
        assert_eq!(
            inbox.watch("client:a", &t, &i, 3),
            Ok(InboxWatch::Delivered)
        );
        let r = read(&mut inbox, "client:a", None, 3);
        assert_eq!((r.deliveries.len(), r.pending), (1, 0));
        // Another caller's watch of the same input is its own.
        assert_eq!(inbox.watch("client:b", &t, &i, 3), Ok(InboxWatch::Started));
    }

    #[test]
    fn the_inbox_is_bounded_and_expires() {
        let mut inbox = ReplyInbox::new("e");
        let t = ThreadId::new("t");
        for i in 0..REPLY_INBOX_MAX_PENDING {
            inbox
                .watch("client:a", &t, &InputId::new(format!("p{i}")), 0)
                .unwrap();
        }
        assert_eq!(
            inbox.watch("client:a", &t, &InputId::new("over"), 0),
            Err(InboxFull::Pending)
        );
        // Past the delivery bound the oldest goes, and a reader behind it is told.
        let mut inbox = ReplyInbox::new("e");
        for i in 0..=REPLY_INBOX_MAX_DELIVERIES {
            let input = InputId::new(format!("d{i}"));
            inbox.watch("client:a", &t, &input, 0).unwrap();
            assert!(inbox.deliver("client:a", delivery("t", input.as_str()), 0));
        }
        let r = inbox
            .read("client:a", None, REPLY_INBOX_MAX_READ + 10, 1)
            .unwrap();
        assert_eq!(r.deliveries.len(), REPLY_INBOX_MAX_READ);
        assert_eq!(r.deliveries[0].delivery_id, "e-2");
        assert_eq!(r.missed, Some(true));
        assert_eq!(read(&mut inbox, "client:a", Some("e-1"), 1).missed, None);
        // After the time to live: watches and deliveries are gone, a late reply files nothing.
        let mut inbox = ReplyInbox::new("e");
        inbox
            .watch("client:a", &t, &InputId::new("late"), 0)
            .unwrap();
        assert!(!inbox.deliver("client:a", delivery("t", "late"), REPLY_INBOX_TTL_MS));
        inbox
            .watch("client:a", &t, &InputId::new("kept"), 0)
            .unwrap();
        assert!(inbox.deliver("client:a", delivery("t", "kept"), 10));
        assert!(
            read(&mut inbox, "client:a", None, 10 + REPLY_INBOX_TTL_MS)
                .deliveries
                .is_empty()
        );
        // Callers are bounded too.
        let mut inbox = ReplyInbox::new("e");
        for c in 0..REPLY_INBOX_MAX_CALLERS {
            inbox
                .watch(&format!("client:{c}"), &t, &InputId::new("i"), 0)
                .unwrap();
        }
        assert_eq!(
            inbox.watch("client:new", &t, &InputId::new("i"), 0),
            Err(InboxFull::Callers)
        );
        // An emptied inbox kept only to say "missed" makes room for a new caller; a reader behind
        // what it remembered is still told (conservatively, every such reader).
        assert!(inbox.deliver("client:0", delivery("t", "i"), 1));
        let late = 1 + REPLY_INBOX_TTL_MS;
        for c in 1..REPLY_INBOX_MAX_CALLERS {
            inbox
                .watch(&format!("client:{c}"), &t, &InputId::new("again"), late)
                .unwrap();
        }
        assert_eq!(
            inbox.watch("client:new", &t, &InputId::new("i"), late),
            Ok(InboxWatch::Started)
        );
        assert_eq!(
            read(&mut inbox, "client:0", Some("e-0"), late).missed,
            Some(true)
        );
    }
}
