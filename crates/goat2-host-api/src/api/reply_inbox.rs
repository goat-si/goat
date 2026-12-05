//! The per-caller reply inbox (docs/lanes/goat2_mcp_reply_delivery.md S3): an outside MCP client that
//! sends to a thread and goes away fetches the replies it missed later with `thread.replies_inbox`.
//! Keyed by the caller identity the host derives from the client's token (`client:<tokenId>`), never
//! by a string the caller chooses; kept in memory with a short time to live and fixed bounds, read by
//! cursor so a read changes nothing.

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
    deliveries: VecDeque<(ThreadReplyDelivery, u64)>,
    /// The highest delivery id evicted by the bound before it expired.
    evicted_through: u64,
    next_id: u64,
}

/// All callers' inboxes. Times are milliseconds on one monotonic clock the caller passes in.
#[derive(Debug, Default)]
pub struct ReplyInbox {
    callers: HashMap<String, CallerInbox>,
}

/// Why a send was not watched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InboxFull {
    /// This caller has [REPLY_INBOX_MAX_PENDING] watches.
    Pending,
    /// [REPLY_INBOX_MAX_CALLERS] callers have inboxes.
    Callers,
}

impl ReplyInbox {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a watch for `input` on `thread`; refused past the bounds.
    pub fn watch(
        &mut self,
        caller: &str,
        thread: &ThreadId,
        input: &InputId,
        now: u64,
    ) -> Result<(), InboxFull> {
        self.prune(now);
        if !self.callers.contains_key(caller) && self.callers.len() >= REPLY_INBOX_MAX_CALLERS {
            return Err(InboxFull::Callers);
        }
        let inbox = self.callers.entry(caller.to_owned()).or_default();
        if inbox.pending.len() >= REPLY_INBOX_MAX_PENDING {
            return Err(InboxFull::Pending);
        }
        inbox
            .pending
            .push((thread.clone(), input.clone(), now + REPLY_INBOX_TTL_MS));
        Ok(())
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
        inbox.next_id += 1;
        delivery.delivery_id = inbox.next_id;
        if inbox.deliveries.len() >= REPLY_INBOX_MAX_DELIVERIES
            && let Some((evicted, _)) = inbox.deliveries.pop_front()
        {
            inbox.evicted_through = evicted.delivery_id;
        }
        inbox
            .deliveries
            .push_back((delivery, now + REPLY_INBOX_TTL_MS));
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

    /// Deliveries after `after` (oldest first, at most `limit` and [REPLY_INBOX_MAX_READ]); a read
    /// changes nothing. `missed` says a delivery after `after` was evicted by the bound unseen.
    pub fn read(&mut self, caller: &str, after: u64, limit: usize, now: u64) -> ThreadRepliesInbox {
        self.prune(now);
        let Some(inbox) = self.callers.get(caller) else {
            return ThreadRepliesInbox {
                deliveries: Vec::new(),
                next_after_delivery_id: after,
                pending: 0,
                missed: None,
            };
        };
        let deliveries: Vec<ThreadReplyDelivery> = inbox
            .deliveries
            .iter()
            .map(|(d, _)| d)
            .filter(|d| d.delivery_id > after)
            .take(limit.clamp(1, REPLY_INBOX_MAX_READ))
            .cloned()
            .collect();
        let next = deliveries.last().map_or(after, |d| d.delivery_id);
        ThreadRepliesInbox {
            deliveries,
            next_after_delivery_id: next,
            pending: inbox.pending.len() as u32,
            missed: (inbox.evicted_through > after).then_some(true),
        }
    }

    /// Drops expired watches and deliveries, and callers with nothing left (their ids restart).
    fn prune(&mut self, now: u64) {
        self.callers.retain(|_, inbox| {
            inbox.pending.retain(|(_, _, expires)| *expires > now);
            while inbox
                .deliveries
                .front()
                .is_some_and(|(_, expires)| *expires <= now)
            {
                inbox.deliveries.pop_front();
            }
            !inbox.pending.is_empty() || !inbox.deliveries.is_empty()
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::ThreadReplyOutcome;

    fn delivery(thread: &str, input: &str) -> ThreadReplyDelivery {
        ThreadReplyDelivery {
            delivery_id: 0,
            thread_id: ThreadId::new(thread),
            in_reply_to_input_id: InputId::new(input),
            outcome: ThreadReplyOutcome::Replied,
            run_id: None,
            reply_seq: Some(7),
            summary: format!("answer to {input}"),
        }
    }

    #[test]
    fn deliveries_go_to_their_own_caller_and_are_read_by_cursor() {
        let mut inbox = ReplyInbox::new();
        let t = ThreadId::new("t");
        inbox.watch("client:a", &t, &InputId::new("i1"), 0).unwrap();
        inbox.watch("client:a", &t, &InputId::new("i2"), 0).unwrap();
        inbox.watch("client:b", &t, &InputId::new("i3"), 0).unwrap();
        // A delivery for an input this caller did not send files nothing.
        assert!(!inbox.deliver("client:a", delivery("t", "i3"), 1));
        assert!(inbox.deliver("client:a", delivery("t", "i1"), 1));
        assert!(inbox.deliver("client:b", delivery("t", "i3"), 1));
        let a = inbox.read("client:a", 0, 50, 2);
        assert_eq!(a.deliveries.len(), 1);
        assert_eq!(a.deliveries[0].summary, "answer to i1");
        assert_eq!(
            (a.next_after_delivery_id, a.pending, a.missed),
            (1, 1, None)
        );
        // Reading again with the cursor returns nothing new; a read changed nothing.
        assert!(inbox.read("client:a", 1, 50, 3).deliveries.is_empty());
        assert_eq!(inbox.read("client:a", 0, 50, 3).deliveries.len(), 1);
        assert_eq!(
            inbox.read("client:b", 0, 50, 3).deliveries[0].summary,
            "answer to i3"
        );
        assert_eq!(inbox.read("client:c", 5, 50, 3).next_after_delivery_id, 5);
    }

    #[test]
    fn the_inbox_is_bounded_and_expires() {
        let mut inbox = ReplyInbox::new();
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
        let mut inbox = ReplyInbox::new();
        for i in 0..=REPLY_INBOX_MAX_DELIVERIES {
            let input = InputId::new(format!("d{i}"));
            inbox.watch("client:a", &t, &input, 0).unwrap();
            assert!(inbox.deliver("client:a", delivery("t", input.as_str()), 0));
        }
        let read = inbox.read("client:a", 0, REPLY_INBOX_MAX_READ + 10, 1);
        assert_eq!(read.deliveries.len(), REPLY_INBOX_MAX_READ);
        assert_eq!(read.deliveries[0].delivery_id, 2);
        assert_eq!(read.missed, Some(true));
        assert_eq!(inbox.read("client:a", 1, 10, 1).missed, None);
        // After the time to live: watches and deliveries are gone, a late reply files nothing.
        let mut inbox = ReplyInbox::new();
        inbox
            .watch("client:a", &t, &InputId::new("late"), 0)
            .unwrap();
        assert!(!inbox.deliver("client:a", delivery("t", "late"), REPLY_INBOX_TTL_MS));
        inbox
            .watch("client:a", &t, &InputId::new("kept"), 0)
            .unwrap();
        assert!(inbox.deliver("client:a", delivery("t", "kept"), 10));
        assert!(
            inbox
                .read("client:a", 0, 10, 10 + REPLY_INBOX_TTL_MS)
                .deliveries
                .is_empty()
        );
        // Callers are bounded too.
        let mut inbox = ReplyInbox::new();
        for c in 0..REPLY_INBOX_MAX_CALLERS {
            inbox
                .watch(&format!("client:{c}"), &t, &InputId::new("i"), 0)
                .unwrap();
        }
        assert_eq!(
            inbox.watch("client:new", &t, &InputId::new("i"), 0),
            Err(InboxFull::Callers)
        );
    }
}
