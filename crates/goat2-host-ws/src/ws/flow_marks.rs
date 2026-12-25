//! How many bytes a phone has been sent and has not confirmed reading (SN-H2a).
//!
//! The transport under a phone's socket takes hundreds of KB before a write waits, so on a slow link a reply
//! queued now arrives only after all of that. While a connection has [FlowMarks::full] bytes unconfirmed its
//! writer takes nothing more from its queues, and what is queued later can still be put in order or dropped.
//!
//! The confirmation is the heartbeat every client already answers: after each [MARK_EVERY_BYTES] the writer sends
//! a `ping` with an `at` of its own, and the `pong` that echoes it says that everything written before it was
//! read. No frame or capability is new. A client that is silent for the whole wait while the limit holds is not
//! one that answers pings: the limit is then dropped for the rest of the connection, which goes on as it did
//! before there was one.

use super::*;
use std::collections::VecDeque;

/// A mark follows each this many written bytes, so a slow phone frees room in steps well below the limit.
const MARK_EVERY_BYTES: u64 = 32 * 1024;

#[derive(Debug)]
pub(super) struct FlowMarks {
    /// 0: no limit (this machine's own UI, the switch, or a client that never answered).
    max_bytes: u64,
    answer_wait: Duration,
    written: u64,
    answered: u64,
    /// The `at` of each unanswered mark, oldest first, and what was written before it.
    marks: VecDeque<(String, u64)>,
    /// `written` at the newest mark.
    marked: u64,
    next_mark: u32,
    /// The last write or answer: a phone still reading a large write is not silent.
    active_at: Instant,
}

impl FlowMarks {
    pub(super) fn new(max_bytes: u64, answer_wait: Duration, now: Instant) -> Self {
        Self {
            max_bytes,
            answer_wait,
            written: 0,
            answered: 0,
            marks: VecDeque::new(),
            marked: 0,
            next_mark: 0,
            active_at: now,
        }
    }

    /// The limit of a connection: only a phone's has one.
    pub(super) fn for_connection(options: &WsOptions, phone: bool) -> Self {
        let max_bytes = if phone {
            options.phone_unanswered_max_bytes
        } else {
            0
        };
        Self::new(max_bytes, options.phone_answer_wait, Instant::now())
    }

    fn on(&self) -> bool {
        self.max_bytes > 0
    }

    /// The writer waits: the limit is reached and an answer is owed. (A limit below [MARK_EVERY_BYTES] can be
    /// reached before the first mark; nothing would ever answer, so it does not hold until there is one.)
    pub(super) fn full(&self) -> bool {
        self.on() && !self.marks.is_empty() && self.written - self.answered >= self.max_bytes
    }

    /// Whether the phone may still be reading what was written before: a mark is unanswered, or nobody can tell.
    pub(super) fn behind(&self) -> bool {
        !self.on() || !self.marks.is_empty()
    }

    pub(super) fn wrote(&mut self, bytes: usize, now: Instant) {
        self.written = self.written.saturating_add(bytes as u64);
        self.active_at = now;
    }

    /// The `ping` frame to write now, when enough was written since the last one.
    pub(super) fn take_mark(&mut self) -> Option<String> {
        if !self.on() || self.written - self.marked < MARK_EVERY_BYTES {
            return None;
        }
        // The heartbeat's time with a counter behind its milliseconds: still RFC 3339, and no two marks (nor a
        // mark and a heartbeat) are alike, so an answer names one mark.
        let now = util::now_rfc3339();
        let at = format!("{}{:06}Z", now.trim_end_matches('Z'), self.next_mark);
        self.next_mark = (self.next_mark + 1) % 1_000_000;
        let frame = serde_json::to_string(&HostFrame::Ping { at: at.clone() }).ok()?;
        self.marks.push_back((at, self.written));
        self.marked = self.written;
        Some(frame)
    }

    /// A `pong` arrived. One that echoes no owed mark (a heartbeat's, or an old one) confirms nothing; one that
    /// skips older marks confirms those too, since frames arrive in order.
    pub(super) fn answered(&mut self, at: &str, now: Instant) {
        let Some(found) = self.marks.iter().position(|(mark, _)| mark == at) else {
            return;
        };
        if let Some((_, written)) = self.marks.drain(..=found).next_back() {
            self.answered = written;
            self.active_at = now;
        }
    }

    /// When the wait at the limit ends without an answer.
    pub(super) fn gives_up_at(&self) -> Instant {
        self.active_at + self.answer_wait
    }

    /// The client does not answer: no limit and no marks from here on.
    pub(super) fn give_up(&mut self) {
        tracing::debug!(
            unanswered = self.written - self.answered,
            "a phone answered no ping while the limit held; its writes are no longer limited"
        );
        self.max_bytes = 0;
        self.marks.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WAIT: Duration = Duration::from_secs(30);
    const KB: usize = 1024;

    fn at(frame: &str) -> String {
        let frame: Value = serde_json::from_str(frame).unwrap();
        assert_eq!(frame["type"], "ping");
        frame["at"].as_str().unwrap().to_owned()
    }

    #[test]
    fn marks_are_distinct_timestamps_and_an_answer_confirms_everything_before_it() {
        let now = Instant::now();
        let mut flow = FlowMarks::new(128 * 1024, WAIT, now);
        let mut marks = Vec::new();
        while !flow.full() {
            flow.wrote(16 * KB, now);
            marks.extend(flow.take_mark().map(|frame| at(&frame)));
        }
        assert_eq!(flow.written, 128 * 1024);
        assert_eq!(marks.len(), 4, "one per 32 KiB");
        let distinct: HashSet<&String> = marks.iter().collect();
        assert_eq!(distinct.len(), 4);
        for mark in &marks {
            // 2026-12-23T00:00:00.123000001Z
            let digits = mark[20..].strip_suffix('Z').unwrap();
            assert!(digits.len() == 9 && digits.parse::<u32>().is_ok(), "{mark}");
        }

        flow.answered("2026-12-23T00:00:00.000Z", now);
        assert!(flow.full(), "a heartbeat's pong confirms nothing");
        flow.answered(&marks[2], now);
        assert_eq!(flow.answered, 96 * 1024, "the skipped marks count");
        assert!(!flow.full() && flow.behind());
        flow.answered(&marks[0], now);
        assert_eq!(flow.answered, 96 * 1024, "an old answer takes nothing back");
        flow.answered(&marks[3], now);
        assert!(!flow.behind());
    }

    #[test]
    fn a_slow_phone_keeps_the_limit_as_long_as_it_answers_or_a_write_ends() {
        let start = Instant::now();
        let mut now = start;
        let mut flow = FlowMarks::new(64 * 1024, WAIT, now);
        let mut owed = VecDeque::new();
        for _ in 0..20 {
            while !flow.full() {
                flow.wrote(32 * KB, now);
                owed.extend(flow.take_mark().map(|frame| at(&frame)));
            }
            now += WAIT - Duration::from_secs(1);
            assert!(now < flow.gives_up_at());
            flow.answered(&owed.pop_front().unwrap(), now);
        }
        // One write that took minutes ended just now: the phone was reading all the while.
        now += Duration::from_secs(300);
        flow.wrote(64 * KB, now);
        assert!(flow.full());
        assert_eq!(flow.gives_up_at(), now + WAIT);
    }

    #[test]
    fn a_silent_client_and_a_local_window_have_no_limit() {
        let now = Instant::now();
        let mut silent = FlowMarks::new(128 * 1024, WAIT, now);
        silent.wrote(500 * KB, now);
        assert!(silent.take_mark().is_some());
        assert!(silent.full());
        silent.give_up();
        let mut local = FlowMarks::for_connection(&WsOptions::default(), false);
        for flow in [&mut silent, &mut local] {
            flow.wrote(5_000 * KB, now);
            assert!(!flow.full());
            assert!(flow.take_mark().is_none());
        }
        let mut phone = FlowMarks::for_connection(&WsOptions::default(), true);
        phone.wrote(500 * KB, now);
        assert!(phone.take_mark().is_some() && phone.full());
    }

    #[test]
    fn a_limit_below_the_mark_distance_never_waits_for_an_answer_nobody_owes() {
        let now = Instant::now();
        let mut flow = FlowMarks::new(1024, WAIT, now);
        flow.wrote(2 * KB, now);
        assert!(flow.take_mark().is_none());
        assert!(!flow.full());
    }
}
