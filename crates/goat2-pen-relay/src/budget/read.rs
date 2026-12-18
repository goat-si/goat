//! What a message being read charges while it arrives (Go's `readMessage` and `readCharge`, `outq.go:133-190`).
//!
//! Go reads a message into a buffer that starts at 4 KiB, grows to 104 KiB, then doubles up to the limit, and charges
//! the large-read pool for whatever the buffer holds past [`READ_ALLOWANCE`]; while it grows, the old and the new
//! buffer both count. [`ReadMeter`] replays that schedule from the number of bytes received, so a Rust relay charges
//! the same amounts at the same points and refuses the same message when the pool cannot take it.

use super::pool::{Budget, FIRST_GROWTH, FIRST_READ_BUFFER, READ_ALLOWANCE, alloc_size, go_cap};

/// The read charges of one message (Go's `readMessage` state: the buffer's capacity and what is charged for it).
#[derive(Debug)]
pub struct ReadMeter {
    cap: usize,
    charged: usize,
    limit: usize,
}

/// The large-read pool or the source's part of it cannot hold the message (Go's `errOverBudget`). Nothing stays
/// charged.
#[derive(Debug, PartialEq, Eq)]
pub struct OverBudget;

impl ReadMeter {
    /// A message of at most `limit` bytes is starting (Go reads `limit + 1` to see one too long).
    pub fn new(limit: usize) -> Self {
        ReadMeter {
            cap: go_cap(FIRST_READ_BUFFER),
            charged: 0,
            limit,
        }
    }

    /// The message now has `received` bytes. Grows the buffer as Go would, charging each step; on [`OverBudget`]
    /// every charge of this message is given back.
    pub fn advance(&mut self, received: usize, budget: &Budget) -> Result<(), OverBudget> {
        self.advance_with(received, budget, |_| {})
    }

    /// [`ReadMeter::advance`] for a real buffer: `grow` is called with each new capacity while the old and the new
    /// buffer are both charged, as Go charges both through `own(buf, next)`, and the charge drops to the new buffer
    /// only once it returns.
    pub fn advance_with(
        &mut self,
        received: usize,
        budget: &Budget,
        mut grow: impl FnMut(usize),
    ) -> Result<(), OverBudget> {
        // Go grows when the buffer is full and it is not past the limit yet (`len(buf) == cap(buf)`, then
        // `len(buf) > limit` returns the message).
        while received >= self.cap && self.cap <= self.limit {
            let next = alloc_size((2 * self.cap).max(FIRST_GROWTH).min(self.limit + 1));
            if !self.hold(self.cap + next, budget) {
                self.release(budget);
                return Err(OverBudget);
            }
            self.cap = go_cap(next);
            grow(self.cap);
            self.hold(self.cap, budget);
        }
        Ok(())
    }

    /// What is charged now; once the message is whole, what stays charged until it is handled (`readCharge`).
    pub fn charged(&self) -> usize {
        self.charged
    }

    /// Gives back everything this message charged.
    pub fn release(&mut self, budget: &Budget) {
        budget.release_read(self.charged);
        self.charged = 0;
    }

    /// Hands the charge of a whole message to its reader, which gives it back once the message is handled.
    pub fn take(&mut self) -> usize {
        std::mem::take(&mut self.charged)
    }

    /// The read buffer's capacity now (Go's `cap(buf)`): the reader fills it before the next step.
    pub fn cap(&self) -> usize {
        self.cap
    }

    fn hold(&mut self, held: usize, budget: &Budget) -> bool {
        let want = held.saturating_sub(READ_ALLOWANCE);
        if want > self.charged && !budget.try_read(want - self.charged) {
            return false;
        }
        if want < self.charged {
            budget.release_read(self.charged - want);
        }
        self.charged = want;
        true
    }
}

/// What a read buffer of capacity `cap` stays charged (`readCharge`).
pub fn read_charge(cap: usize) -> usize {
    cap.saturating_sub(READ_ALLOWANCE)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::budget::BudgetConfig;
    use crate::budget::pool::{Pool, Source};
    use crate::contract::MESSAGE_MAX;

    fn budget(max_reading: usize) -> (Arc<Pool>, Budget) {
        let pool = Arc::new(Pool::new(&BudgetConfig {
            max_reading,
            ..BudgetConfig::default()
        }));
        let b = Budget::new(Arc::clone(&pool), Arc::new(Source::default()));
        (pool, b)
    }

    /// Go's buffer capacities and charges, as `readMessage` computes them for a 1 MiB limit.
    #[test]
    fn the_buffer_grows_and_charges_as_go_read_message() {
        let (pool, b) = budget(1 << 30);
        let mut m = ReadMeter::new(MESSAGE_MAX);
        let steps = [
            (100, 0),
            // A full first buffer grows to 104 KiB, still within the allowance.
            (4096, 0),
            ((104 << 10) - 1, 0),
            // At 104 KiB it grows to 208 KiB: 100 KiB past the allowance stay charged.
            (104 << 10, 100 << 10),
            ((208 << 10) + 1, 308 << 10),
            (416 << 10, 724 << 10),
            // The last step is the limit plus one byte, in whole pages: 1032 KiB.
            (832 << 10, 924 << 10),
            (MESSAGE_MAX + 1, 924 << 10),
        ];
        for (received, want) in steps {
            m.advance(received, &b).unwrap();
            assert_eq!(m.charged(), want, "after {received} bytes");
            assert_eq!(pool.reading(), want as i64);
        }
        assert_eq!(read_charge(1032 << 10), 924 << 10);
        m.release(&b);
        assert_eq!(pool.reading(), 0);
    }

    #[test]
    fn a_message_of_up_to_96_kib_is_read_with_a_full_large_read_pool() {
        // share_internal_test.go:79-89.
        let (pool, b) = budget(32 << 20);
        let filler = Budget::new(Arc::clone(&pool), Arc::new(Source::default()));
        // Fill the pool from other sources (each may hold an eighth).
        for _ in 0..8 {
            let other = Budget::new(Arc::clone(&pool), Arc::new(Source::default()));
            assert!(other.try_read(4 << 20));
        }
        assert!(!filler.try_read(1));
        for size in [73 << 10, 96 << 10] {
            let mut m = ReadMeter::new(MESSAGE_MAX);
            m.advance(size + 1, &b).unwrap();
            assert_eq!(m.charged(), 0, "{size}");
        }
    }

    #[test]
    fn a_partly_read_message_counts_until_it_would_pass_the_budget() {
        // held_internal_test.go:105-136: MaxReading 8 MiB, so one source may hold 1 MiB of it.
        let (pool, b) = budget(8 << 20);
        let mut m = ReadMeter::new(MESSAGE_MAX);
        m.advance(300 << 10, &b).unwrap();
        assert!(pool.reading() >= (300 << 10) - READ_ALLOWANCE as i64);
        // Growing from 416 KiB to 832 KiB holds both: 1140 KiB, past the source's 1 MiB.
        assert_eq!(m.advance(MESSAGE_MAX + 1, &b), Err(OverBudget));
        assert_eq!(pool.reading(), 0);
        assert_eq!(m.charged(), 0);
    }

    #[test]
    fn an_answer_sized_limit_never_grows() {
        let (pool, b) = budget(1);
        let mut m = ReadMeter::new(crate::contract::ANSWER_LEN);
        m.advance(crate::contract::ANSWER_LEN + 1, &b).unwrap();
        assert_eq!(pool.reading(), 0);
    }

    #[test]
    fn the_old_and_new_buffer_stay_charged_while_the_buffer_grows() {
        // outq.go:145-151: `hold(cap(buf) + next)` covers `own(buf, next)`, the copy into the new buffer.
        let (pool, b) = budget(1 << 30);
        let mut m = ReadMeter::new(MESSAGE_MAX);
        m.advance(300 << 10, &b).unwrap();
        let mut seen = Vec::new();
        m.advance_with(416 << 10, &b, |cap| seen.push((cap, pool.reading())))
            .unwrap();
        // Growing from 416 KiB to 832 KiB holds 1248 KiB, 1140 KiB past the allowance, until the new buffer exists.
        assert_eq!(seen, vec![(832 << 10, 1140 << 10)]);
        assert_eq!(pool.reading(), 724 << 10);
        m.release(&b);
    }
}
