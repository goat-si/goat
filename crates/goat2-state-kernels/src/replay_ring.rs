//! The latest events of one log, bounded by count and bytes, and what a reconnecting client gets from them.
//!
//! The ring holds a run of consecutive sequence numbers that ends at the last one. A client's cursor gets every later event
//! in order, or a reason to load a fresh view. It never gets a list with a hole.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResetReason {
    /// The log was rebuilt.
    EpochChanged,
    /// The cursor is past the end.
    InvalidCursor,
    /// Events after the cursor are no longer in the ring.
    TooFarBehind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushRefusal {
    NotConsecutive { expected: u64 },
    SequenceExhausted,
}

/// What a push did. An event over the byte cap is not kept and empties the ring.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pushed {
    pub kept: bool,
    pub evicted: usize,
}

/// A new epoch must be above the current one, or an old cursor would look valid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EpochReused;

#[derive(Debug, Clone)]
struct Slot<T> {
    item: T,
    bytes: u64,
}

/// At most `N` events. `N` must not be zero, which the compiler checks.
#[derive(Debug, Clone)]
pub struct ReplayRing<T, const N: usize> {
    slots: [Option<Slot<T>>; N],
    /// The slot of the oldest event.
    head: usize,
    len: usize,
    bytes: u64,
    max_bytes: u64,
    epoch: u64,
    last_seq: u64,
}

impl<T, const N: usize> ReplayRing<T, N> {
    /// An empty ring for a log whose last event is `last_seq` (0 for a new log).
    pub const fn new(epoch: u64, last_seq: u64, max_bytes: u64) -> Self {
        const { assert!(N > 0) };
        Self {
            slots: [const { None }; N],
            head: 0,
            len: 0,
            bytes: 0,
            max_bytes,
            epoch,
            last_seq,
        }
    }

    /// Adds the next event and drops the oldest ones over either bound.
    pub fn push(&mut self, seq: u64, item: T, bytes: u64) -> Result<Pushed, PushRefusal> {
        let expected = self
            .last_seq
            .checked_add(1)
            .ok_or(PushRefusal::SequenceExhausted)?;
        if seq != expected {
            return Err(PushRefusal::NotConsecutive { expected });
        }
        self.last_seq = seq;
        let before = self.len;
        let Some(room) = self.max_bytes.checked_sub(bytes) else {
            self.clear();
            return Ok(Pushed {
                kept: false,
                evicted: before,
            });
        };
        while self.len > 0 && (self.len >= N || self.bytes > room) {
            self.evict_oldest();
        }
        let evicted = before - self.len;
        let at = self.index(self.len);
        if let Some(slot) = self.slots.get_mut(at) {
            *slot = Some(Slot { item, bytes });
            self.len += 1;
            self.bytes += bytes;
        }
        Ok(Pushed {
            kept: true,
            evicted,
        })
    }

    /// Every event after `seq`, oldest first.
    pub fn resume(&self, epoch: u64, seq: u64) -> Result<Resume<'_, T, N>, ResetReason> {
        if epoch != self.epoch {
            return Err(ResetReason::EpochChanged);
        }
        let missing = self
            .last_seq
            .checked_sub(seq)
            .ok_or(ResetReason::InvalidCursor)?;
        match usize::try_from(missing) {
            Ok(missing) if missing <= self.len => Ok(Resume {
                ring: self,
                seq,
                offset: self.len - missing,
            }),
            _ => Err(ResetReason::TooFarBehind),
        }
    }

    /// The log was rebuilt and now ends at `last_seq`.
    pub fn begin_epoch(&mut self, epoch: u64, last_seq: u64) -> Result<(), EpochReused> {
        if epoch <= self.epoch {
            return Err(EpochReused);
        }
        self.clear();
        self.epoch = epoch;
        self.last_seq = last_seq;
        Ok(())
    }

    /// The slot `offset` places after the oldest event. Both are at most `N`, and no sum passes `N`.
    const fn index(&self, offset: usize) -> usize {
        let to_end = N - self.head;
        if offset < to_end {
            self.head + offset
        } else {
            offset - to_end
        }
    }

    fn evict_oldest(&mut self) {
        if let Some(old) = self.slots.get_mut(self.head).and_then(Option::take) {
            self.bytes -= old.bytes;
            self.head = self.index(1);
            self.len -= 1;
        }
    }

    fn clear(&mut self) {
        self.slots = [const { None }; N];
        self.head = 0;
        self.len = 0;
        self.bytes = 0;
    }

    pub const fn len(&self) -> usize {
        self.len
    }

    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub const fn bytes(&self) -> u64 {
        self.bytes
    }

    pub const fn epoch(&self) -> u64 {
        self.epoch
    }

    pub const fn last_seq(&self) -> u64 {
        self.last_seq
    }
}

/// The events after a cursor, each with its sequence number.
#[derive(Debug, Clone)]
pub struct Resume<'a, T, const N: usize> {
    ring: &'a ReplayRing<T, N>,
    seq: u64,
    offset: usize,
}

impl<'a, T, const N: usize> Iterator for Resume<'a, T, N> {
    type Item = (u64, &'a T);

    fn next(&mut self) -> Option<Self::Item> {
        if self.offset >= self.ring.len {
            return None;
        }
        let slot = self
            .ring
            .slots
            .get(self.ring.index(self.offset))?
            .as_ref()?;
        self.seq += 1;
        self.offset += 1;
        Some((self.seq, &slot.item))
    }
}

#[cfg(kani)]
#[path = "proofs/replay_ring.rs"]
mod proofs;
