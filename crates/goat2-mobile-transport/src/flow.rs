//! The S2 credit window and the stream scheduler.
//!
//! S2 (VT delta) frames are limited to [CREDIT_WINDOW_BYTES] of unacknowledged payload. The receiver
//! acknowledges cumulatively after every [ACK_WINDOW_FRAMES] frames, or as soon as half a window is
//! unacknowledged. One S2 frame is at most half a window ([MAX_VT_FRAME_BYTES]); a sender is blocked
//! only when more than half a window is in flight, which is exactly when the receiver acknowledges,
//! so the window can never deadlock. S0 (control) frames are never credit-limited and always go first.
//!
//! The window can adapt to the path ([AdaptiveCreditWindow]). The receiver never learns its size and keeps
//! its fixed rule, so an adaptive sender also keeps sending above a small window until the receiver owes an
//! acknowledgement ([ACK_WINDOW_FRAMES] frames or half of [CREDIT_WINDOW_BYTES]).

use crate::frame::StreamId;
use std::collections::VecDeque;

/// Unacknowledged S2 payload a sender may have in flight, before it adapts.
pub const CREDIT_WINDOW_BYTES: usize = 256 * 1024;
/// The bounds of an adaptive window.
pub const MIN_CREDIT_WINDOW_BYTES: usize = 64 * 1024;
pub const MAX_CREDIT_WINDOW_BYTES: usize = 1024 * 1024;
/// Queuing delay above which an adaptive window shrinks; it grows only below half of it.
pub const TARGET_QUEUE_DELAY_MS: u64 = 60;
/// The window grows at least this much at a time.
const GROW_STEP_BYTES: usize = 32 * 1024;
/// How long a round trip counts as the path's shortest.
const MIN_RTT_WINDOW_MS: u64 = 30_000;
/// Smallest frame limit of an adaptive window.
const MIN_FRAME_LIMIT_BYTES: usize = 32 * 1024;
/// The receiver acknowledges at least every this many S2 frames.
pub const ACK_WINDOW_FRAMES: u32 = 4;
/// Largest S2 frame payload; a larger delta goes on the ordered text path instead.
pub const MAX_VT_FRAME_BYTES: usize = CREDIT_WINDOW_BYTES / 2;

/// A peer broke the flow protocol; the connection closes.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FlowError {
    #[error("acknowledgement for frame {0}, which was never sent")]
    AckBeyondSent(u32),
    #[error("frame {got} out of order (expected {expected})")]
    OutOfOrder { expected: u32, got: u32 },
    #[error("S2 frame of {0} bytes is over the {MAX_VT_FRAME_BYTES}-byte limit")]
    FrameTooLarge(usize),
    #[error("no credit for this frame")]
    NoCredit,
}

/// Sizes the credit window to the path: large enough to fill it, small enough that output does not queue in
/// front of an echo for longer than [TARGET_QUEUE_DELAY_MS]. Times are milliseconds of one monotonic clock.
#[derive(Debug)]
pub struct AdaptiveCreditWindow {
    window: usize,
    /// Round trips of the last [MIN_RTT_WINDOW_MS] that can still be the shortest: ascending.
    shortest: VecDeque<(u64, u64)>,
    bytes_per_sec: Option<f64>,
    last_ack_ms: Option<u64>,
    /// The next shrink waits until acknowledgements show what this one did.
    shrink_after_ms: u64,
    /// The window at the start of this round trip: it at most doubles until the next.
    round: (u64, usize),
}

impl Default for AdaptiveCreditWindow {
    fn default() -> Self {
        Self {
            window: CREDIT_WINDOW_BYTES,
            shortest: VecDeque::new(),
            bytes_per_sec: None,
            last_ack_ms: None,
            shrink_after_ms: 0,
            round: (0, CREDIT_WINDOW_BYTES),
        }
    }
}

/// One acknowledgement, as the sender saw it.
#[derive(Debug, Clone, Copy)]
struct Delivery {
    now_ms: u64,
    /// When the oldest and the newest frame it frees were sent.
    first_sent_ms: u64,
    last_sent_ms: u64,
    bytes: usize,
    /// The most that was in flight since the last acknowledgement.
    peak: usize,
}

impl AdaptiveCreditWindow {
    fn on_ack(&mut self, ack: Delivery) {
        // The receiver acknowledges when the newest frame arrives, so that frame timed the round trip.
        let rtt = ack.now_ms.saturating_sub(ack.last_sent_ms).max(1);
        while self.shortest.back().is_some_and(|&(_, kept)| kept >= rtt) {
            self.shortest.pop_back();
        }
        self.shortest.push_back((ack.now_ms, rtt));
        while self
            .shortest
            .front()
            .is_some_and(|&(at, _)| ack.now_ms.saturating_sub(at) > MIN_RTT_WINDOW_MS)
        {
            self.shortest.pop_front();
        }
        let shortest = self.shortest.front().map_or(rtt, |&(_, rtt)| rtt);

        // Idle time before the oldest frame was sent says nothing about the path.
        let since = ack.first_sent_ms.max(self.last_ack_ms.unwrap_or(0));
        self.last_ack_ms = Some(ack.now_ms);
        let elapsed = ack.now_ms.saturating_sub(since).max(1);
        let sample = ack.bytes as f64 * 1000.0 / elapsed as f64;
        let rate = self
            .bytes_per_sec
            .map_or(sample, |rate| rate * 0.875 + sample * 0.125);
        self.bytes_per_sec = Some(rate);

        let queued = rtt - shortest;
        if queued > TARGET_QUEUE_DELAY_MS {
            if ack.now_ms >= self.shrink_after_ms {
                self.window = (self.window * 3 / 4).max(MIN_CREDIT_WINDOW_BYTES);
                self.shrink_after_ms = ack.now_ms + rtt;
                self.round = (ack.now_ms + shortest, self.window);
            }
        } else if queued <= TARGET_QUEUE_DELAY_MS / 2 && ack.peak >= self.window / 2 {
            if ack.now_ms >= self.round.0 {
                self.round = (ack.now_ms + shortest, self.window);
            }
            let path = ((rate * shortest as f64 / 1000.0) as usize)
                .clamp(MIN_CREDIT_WINDOW_BYTES, MAX_CREDIT_WINDOW_BYTES);
            self.window = (self.window + GROW_STEP_BYTES)
                .max(path * 2)
                .min(self.round.1 * 2)
                .min(MAX_CREDIT_WINDOW_BYTES)
                .max(self.window);
        }
    }
}

#[derive(Debug)]
struct Sent {
    seq: u32,
    len: usize,
    at_ms: u64,
}

/// The sending side of the S2 window.
#[derive(Debug)]
pub struct CreditWindow {
    window: usize,
    adaptive: Option<AdaptiveCreditWindow>,
    next_seq: u32,
    in_flight: VecDeque<Sent>,
    in_flight_bytes: usize,
    /// The most in flight since the last acknowledgement.
    peak: usize,
}

impl Default for CreditWindow {
    fn default() -> Self {
        Self::new(CREDIT_WINDOW_BYTES)
    }
}

impl CreditWindow {
    pub fn new(window: usize) -> Self {
        Self {
            window,
            adaptive: None,
            next_seq: 0,
            in_flight: VecDeque::new(),
            in_flight_bytes: 0,
            peak: 0,
        }
    }

    /// A window that starts at [CREDIT_WINDOW_BYTES] and adapts to the path. Its times come from
    /// [Self::on_send_at] and [Self::on_ack_at].
    pub fn adaptive() -> Self {
        Self {
            adaptive: Some(AdaptiveCreditWindow::default()),
            ..Self::default()
        }
    }

    /// The window now.
    pub fn window(&self) -> usize {
        self.adaptive.as_ref().map_or(self.window, |a| a.window)
    }

    /// The largest frame that may be sent now. Never above [MAX_VT_FRAME_BYTES] when adaptive: the
    /// receiver refuses more.
    pub fn max_frame(&self) -> usize {
        match &self.adaptive {
            Some(a) => (a.window / 2).clamp(MIN_FRAME_LIMIT_BYTES, MAX_VT_FRAME_BYTES),
            None => self.window / 2,
        }
    }

    /// The receiver has an acknowledgement due, or on its way, for what is in flight.
    fn ack_owed(&self) -> bool {
        self.in_flight.len() >= ACK_WINDOW_FRAMES as usize
            || self.in_flight_bytes >= CREDIT_WINDOW_BYTES / 2
    }

    pub fn in_flight_bytes(&self) -> usize {
        self.in_flight_bytes
    }

    /// The sequence number the next sent frame gets.
    pub fn next_seq(&self) -> u32 {
        self.next_seq
    }

    /// Whether a frame of `len` bytes fits now.
    pub fn can_send(&self, len: usize) -> bool {
        len <= self.max_frame()
            && (self.in_flight_bytes + len <= self.window()
                || self.adaptive.is_some() && !self.ack_owed())
    }

    /// Whether any frame up to [Self::max_frame] fits now: a writer checks this before it takes
    /// a frame whose size it does not know yet.
    pub fn has_room_for_any(&self) -> bool {
        self.can_send(self.max_frame())
    }

    /// Records a sent frame and returns its sequence number.
    pub fn on_send(&mut self, len: usize) -> Result<u32, FlowError> {
        self.on_send_at(len, 0)
    }

    /// [Self::on_send] at a time of the caller's monotonic clock.
    pub fn on_send_at(&mut self, len: usize, now_ms: u64) -> Result<u32, FlowError> {
        if len > self.max_frame() {
            return Err(FlowError::FrameTooLarge(len));
        }
        if !self.can_send(len) {
            return Err(FlowError::NoCredit);
        }
        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1);
        self.in_flight.push_back(Sent {
            seq,
            len,
            at_ms: now_ms,
        });
        self.in_flight_bytes += len;
        self.peak = self.peak.max(self.in_flight_bytes);
        Ok(seq)
    }

    /// Frees every frame through `through`. An acknowledgement of an unsent frame is a protocol error;
    /// a repeated one is harmless.
    pub fn on_ack(&mut self, through: u32) -> Result<(), FlowError> {
        self.on_ack_at(through, 0)
    }

    /// [Self::on_ack] at a time of the caller's monotonic clock: adapts an adaptive window.
    pub fn on_ack_at(&mut self, through: u32, now_ms: u64) -> Result<(), FlowError> {
        let sent = self.next_seq.wrapping_sub(1);
        if self.next_seq == 0 || seq_after(through, sent) {
            return Err(FlowError::AckBeyondSent(through));
        }
        let mut freed: Option<Delivery> = None;
        while let Some(sent) = self
            .in_flight
            .pop_front_if(|sent| !seq_after(sent.seq, through))
        {
            self.in_flight_bytes -= sent.len;
            let delivery = freed.get_or_insert(Delivery {
                now_ms,
                first_sent_ms: sent.at_ms,
                last_sent_ms: sent.at_ms,
                bytes: 0,
                peak: self.peak,
            });
            delivery.last_sent_ms = sent.at_ms;
            delivery.bytes += sent.len;
        }
        if let Some(delivery) = freed {
            self.peak = self.in_flight_bytes;
            if let Some(adaptive) = &mut self.adaptive {
                adaptive.on_ack(delivery);
            }
        }
        Ok(())
    }
}

/// `a` comes after `b` in wrapping sequence order.
fn seq_after(a: u32, b: u32) -> bool {
    a != b && a.wrapping_sub(b) < u32::MAX / 2
}

/// The receiving side of the S2 window: checks the order and says when to acknowledge.
#[derive(Debug, Default)]
pub struct AckTracker {
    expected: u32,
    unacked_frames: u32,
    unacked_bytes: usize,
}

impl AckTracker {
    /// Records a received frame; returns the sequence number to acknowledge through, when due.
    pub fn on_frame(&mut self, seq: u32, len: usize) -> Result<Option<u32>, FlowError> {
        if seq != self.expected {
            return Err(FlowError::OutOfOrder {
                expected: self.expected,
                got: seq,
            });
        }
        if len > MAX_VT_FRAME_BYTES {
            return Err(FlowError::FrameTooLarge(len));
        }
        self.expected = seq.wrapping_add(1);
        self.unacked_frames += 1;
        self.unacked_bytes += len;
        if self.unacked_frames >= ACK_WINDOW_FRAMES || self.unacked_bytes >= CREDIT_WINDOW_BYTES / 2
        {
            self.unacked_frames = 0;
            self.unacked_bytes = 0;
            return Ok(Some(seq));
        }
        Ok(None)
    }
}

/// Orders outgoing frames: S0 at once, then S2 while it has credit, then S1. S2 waiting for credit
/// never blocks S1 or S0.
#[derive(Debug, Default)]
pub struct Scheduler<T> {
    control: VecDeque<T>,
    vt: VecDeque<(T, usize)>,
    bulk: VecDeque<T>,
    pub credit: CreditWindow,
}

impl<T> Scheduler<T> {
    pub fn new() -> Self {
        Self {
            control: VecDeque::new(),
            vt: VecDeque::new(),
            bulk: VecDeque::new(),
            credit: CreditWindow::default(),
        }
    }

    /// Queues a frame. `len` is its payload size (only S2 counts it).
    pub fn push(&mut self, stream: StreamId, item: T, len: usize) -> Result<(), FlowError> {
        match stream {
            StreamId::Control => self.control.push_back(item),
            StreamId::Bulk => self.bulk.push_back(item),
            StreamId::VtDelta => {
                if len > MAX_VT_FRAME_BYTES {
                    return Err(FlowError::FrameTooLarge(len));
                }
                self.vt.push_back((item, len));
            }
        }
        Ok(())
    }

    /// The next frame to write, with its stream and (for S2) its sequence number.
    pub fn next_frame(&mut self) -> Option<(StreamId, Option<u32>, T)> {
        if let Some(item) = self.control.pop_front() {
            return Some((StreamId::Control, None, item));
        }
        if let Some(&(_, len)) = self.vt.front()
            && self.credit.can_send(len)
        {
            let (item, len) = self.vt.pop_front()?;
            let seq = self.credit.on_send(len).ok()?;
            return Some((StreamId::VtDelta, Some(seq), item));
        }
        self.bulk
            .pop_front()
            .map(|item| (StreamId::Bulk, None, item))
    }

    /// S2 frames waiting for credit.
    pub fn vt_waiting(&self) -> usize {
        self.vt.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn s2_stops_at_the_window_while_s0_and_s1_keep_going() {
        let mut s = Scheduler::new();
        for i in 0..10 {
            s.push(StreamId::VtDelta, format!("vt{i}"), 64 * 1024)
                .unwrap();
        }
        s.push(StreamId::Bulk, "bulk".to_string(), 1).unwrap();
        s.push(StreamId::Control, "ctl".to_string(), 1).unwrap();
        let order: Vec<_> = std::iter::from_fn(|| s.next_frame())
            .map(|(_, _, t)| t)
            .collect();
        assert_eq!(
            order,
            ["ctl", "vt0", "vt1", "vt2", "vt3", "bulk"],
            "4 x 64 KiB fill 256 KiB"
        );
        assert_eq!(s.credit.in_flight_bytes(), CREDIT_WINDOW_BYTES);
        assert_eq!(s.vt_waiting(), 6);

        // Control preempts even with S2 blocked and frames waiting.
        s.push(StreamId::Control, "ctl2".to_string(), 1).unwrap();
        assert_eq!(
            s.next_frame().map(|(st, _, t)| (st, t)),
            Some((StreamId::Control, "ctl2".into()))
        );
        assert!(s.next_frame().is_none(), "S2 waits for credit");

        s.credit.on_ack(1).unwrap();
        let resumed: Vec<_> = std::iter::from_fn(|| s.next_frame())
            .map(|(_, seq, t)| (seq, t))
            .collect();
        assert_eq!(
            resumed,
            [(Some(4), "vt4".to_string()), (Some(5), "vt5".to_string())]
        );
    }

    #[test]
    fn receiver_acks_every_four_frames_or_half_a_window() {
        let mut rx = AckTracker::default();
        assert_eq!(rx.on_frame(0, 10).unwrap(), None);
        assert_eq!(rx.on_frame(1, 10).unwrap(), None);
        assert_eq!(rx.on_frame(2, 10).unwrap(), None);
        assert_eq!(rx.on_frame(3, 10).unwrap(), Some(3), "ackWindow=4");
        assert_eq!(
            rx.on_frame(4, MAX_VT_FRAME_BYTES).unwrap(),
            Some(4),
            "half a window"
        );
        assert_eq!(
            rx.on_frame(9, 1),
            Err(FlowError::OutOfOrder {
                expected: 5,
                got: 9
            })
        );
    }

    /// A link that sends one frame after the other at `bytes_per_ms` and takes `one_way_ms` each way, with
    /// the shipped receiver at the far end. Runs for `run_ms` with frames of `len(window)` always waiting.
    struct Link {
        tx: CreditWindow,
        rx: AckTracker,
        now: u64,
        link_free: f64,
        arrivals: VecDeque<(u64, u32, usize)>,
        acks: VecDeque<(u64, u32)>,
        delivered: usize,
    }

    impl Link {
        fn new() -> Self {
            Self {
                tx: CreditWindow::adaptive(),
                rx: AckTracker::default(),
                now: 0,
                link_free: 0.0,
                arrivals: VecDeque::new(),
                acks: VecDeque::new(),
                delivered: 0,
            }
        }

        fn run(
            &mut self,
            run_ms: u64,
            bytes_per_ms: f64,
            one_way_ms: u64,
            len: fn(usize) -> usize,
        ) {
            let end = self.now + run_ms;
            while self.now < end {
                while let Some((_, seq, len)) = self.arrivals.pop_front_if(|a| a.0 <= self.now) {
                    self.delivered += len;
                    if let Some(through) = self.rx.on_frame(seq, len).unwrap() {
                        self.acks.push_back((self.now + one_way_ms, through));
                    }
                }
                while let Some((_, through)) = self.acks.pop_front_if(|a| a.0 <= self.now) {
                    self.tx.on_ack_at(through, self.now).unwrap();
                }
                loop {
                    let len = len(self.tx.window()).min(self.tx.max_frame());
                    if !self.tx.can_send(len) {
                        break;
                    }
                    let seq = self.tx.on_send_at(len, self.now).unwrap();
                    self.link_free =
                        self.link_free.max(self.now as f64) + len as f64 / bytes_per_ms;
                    self.arrivals
                        .push_back((self.link_free.ceil() as u64 + one_way_ms, seq, len));
                }
                assert!(
                    !self.arrivals.is_empty() || !self.acks.is_empty(),
                    "stalled: nothing on the way and no room to send"
                );
                self.now += 1;
            }
        }
    }

    fn quarter(window: usize) -> usize {
        (window / 4).clamp(16 * 1024, 64 * 1024)
    }

    #[test]
    fn the_window_grows_to_fill_a_fast_distant_path() {
        // 100 Mbit/s, 80 ms round trip: about 1 MB fits on the path.
        let mut link = Link::new();
        link.run(5_000, 12_500.0, 40, quarter);
        assert_eq!(link.tx.window(), MAX_CREDIT_WINDOW_BYTES);
        let before = link.delivered;
        link.run(1_000, 12_500.0, 40, quarter);
        let fixed = CREDIT_WINDOW_BYTES * 1000 / 80;
        assert!(
            link.delivered - before > fixed * 2,
            "faster than a fixed window"
        );
    }

    #[test]
    fn the_window_shrinks_on_a_congested_path_and_never_stalls() {
        let mut link = Link::new();
        link.run(5_000, 12_500.0, 20, quarter);
        assert!(link.tx.window() > CREDIT_WINDOW_BYTES);
        // The path drops to 2 Mbit/s with everything already in flight.
        link.run(15_000, 250.0, 20, quarter);
        assert_eq!(link.tx.window(), MIN_CREDIT_WINDOW_BYTES);
    }

    #[test]
    fn a_window_at_its_minimum_never_stalls_whatever_the_frames() {
        for len in [
            (|_| 1) as fn(usize) -> usize,
            |_| 10_000,
            |_| 33_000,
            |_| usize::MAX,
        ] {
            let mut link = Link::new();
            for _ in 0..40 {
                // Every acknowledgement looks congested: a jump from 1 ms to a 400 ms round trip.
                link.run(300, 40_000.0, 1, len);
                link.run(1_500, 20.0, 200, len);
            }
            assert!(link.tx.window() >= MIN_CREDIT_WINDOW_BYTES);
        }
    }

    #[test]
    fn one_congested_round_trip_shrinks_the_window_once() {
        let mut tx = CreditWindow::adaptive();
        tx.on_send_at(1000, 0).unwrap();
        tx.on_ack_at(0, 10).unwrap();
        for _ in 0..8 {
            tx.on_send_at(20_000, 100).unwrap();
        }
        tx.on_ack_at(4, 300).unwrap();
        tx.on_ack_at(8, 301).unwrap();
        assert_eq!(tx.window(), CREDIT_WINDOW_BYTES * 3 / 4);
    }

    #[test]
    fn window_rules_cannot_deadlock_and_refuse_bad_acks() {
        let mut tx = CreditWindow::default();
        let mut rx = AckTracker::default();
        // Worst case: frames just under the limit. Whenever the sender is blocked, the receiver has
        // already acknowledged something.
        let mut acked_any = false;
        for round in 0..64u32 {
            let len = MAX_VT_FRAME_BYTES - (round as usize % 3);
            if !tx.can_send(len) {
                assert!(acked_any, "blocked without an acknowledgement on the way");
            }
            let seq = tx.on_send(len).unwrap();
            if let Some(through) = rx.on_frame(seq, len).unwrap() {
                tx.on_ack(through).unwrap();
                acked_any = true;
            }
        }
        assert_eq!(
            tx.on_send(MAX_VT_FRAME_BYTES + 1),
            Err(FlowError::FrameTooLarge(MAX_VT_FRAME_BYTES + 1))
        );
        let mut fresh = CreditWindow::default();
        assert_eq!(fresh.on_ack(0), Err(FlowError::AckBeyondSent(0)));
        fresh.on_send(1).unwrap();
        assert_eq!(fresh.on_ack(5), Err(FlowError::AckBeyondSent(5)));
        fresh.on_ack(0).unwrap();
        fresh.on_ack(0).unwrap();
        assert_eq!(fresh.in_flight_bytes(), 0);
    }
}
