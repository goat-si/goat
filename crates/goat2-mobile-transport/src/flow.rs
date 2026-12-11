//! The S2 credit window and the stream scheduler.
//!
//! S2 (VT delta) frames are limited to [CREDIT_WINDOW_BYTES] of unacknowledged payload. The receiver
//! acknowledges cumulatively after every [ACK_WINDOW_FRAMES] frames, or as soon as half a window is
//! unacknowledged. One S2 frame is at most half a window ([MAX_VT_FRAME_BYTES]); a sender is blocked
//! only when more than half a window is in flight, which is exactly when the receiver acknowledges,
//! so the window can never deadlock. S0 (control) frames are never credit-limited and always go first.

use crate::frame::StreamId;
use std::collections::VecDeque;

/// Unacknowledged S2 payload a sender may have in flight.
pub const CREDIT_WINDOW_BYTES: usize = 256 * 1024;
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

/// The sending side of the S2 window.
#[derive(Debug)]
pub struct CreditWindow {
    window: usize,
    next_seq: u32,
    in_flight: VecDeque<(u32, usize)>,
    in_flight_bytes: usize,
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
            next_seq: 0,
            in_flight: VecDeque::new(),
            in_flight_bytes: 0,
        }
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
        len <= self.window / 2 && self.in_flight_bytes + len <= self.window
    }

    /// Whether any frame up to [MAX_VT_FRAME_BYTES] fits now: a writer checks this before it takes
    /// a frame whose size it does not know yet.
    pub fn has_room_for_any(&self) -> bool {
        self.can_send(self.window / 2)
    }

    /// Records a sent frame and returns its sequence number.
    pub fn on_send(&mut self, len: usize) -> Result<u32, FlowError> {
        if len > self.window / 2 {
            return Err(FlowError::FrameTooLarge(len));
        }
        if !self.can_send(len) {
            return Err(FlowError::NoCredit);
        }
        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1);
        self.in_flight.push_back((seq, len));
        self.in_flight_bytes += len;
        Ok(seq)
    }

    /// Frees every frame through `through`. An acknowledgement of an unsent frame is a protocol error;
    /// a repeated one is harmless.
    pub fn on_ack(&mut self, through: u32) -> Result<(), FlowError> {
        let sent = self.next_seq.wrapping_sub(1);
        if self.next_seq == 0 || seq_after(through, sent) {
            return Err(FlowError::AckBeyondSent(through));
        }
        while let Some(&(seq, len)) = self.in_flight.front() {
            if seq_after(seq, through) {
                break;
            }
            self.in_flight.pop_front();
            self.in_flight_bytes -= len;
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
