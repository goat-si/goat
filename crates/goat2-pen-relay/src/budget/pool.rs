//! The memory every socket's queued and partly read messages hold: the relay-wide totals, each source's share of
//! them, and what one socket charges (Go's `budget`, `source`, `reserve`, `try`, `release`, `tryRead`,
//! `countRead`, `shareLocked`, `allocSize`; `outq.go:16-122`, `relayserver.go:463-485`).
//!
//! Every byte the relay holds for a socket's messages is charged before it is held and until it is let go, so the caps
//! bound memory rather than payload sizes. Charges follow Go's allocator: a buffer of n bytes costs what Go's `make`
//! would reserve for it ([`go_cap`]), so the same traffic trips the same limits in both relays.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use super::BudgetConfig;

/// What one socket may hold for the message it is reading without a charge: a ping, an ACK or a whole Noise message
/// (64 KiB) always gets read, whoever fills the budgets (`readAllowance`).
pub const READ_ALLOWANCE: usize = (4 << 10) + FIRST_GROWTH;
/// The read buffer after its first 4 KiB: room for a 96 KiB message and the byte that shows it ended, so such a
/// message never needs the large-read pool (`firstGrowth`).
pub const FIRST_GROWTH: usize = 104 << 10;
/// The read buffer a message starts in.
pub const FIRST_READ_BUFFER: usize = 4 << 10;

/// The relay-wide totals: queued (session data) and large reads, with their caps.
#[derive(Debug)]
pub struct Pool {
    queued: AtomicI64,
    reading: AtomicI64,
    max_queued: i64,
    max_per_source: i64,
    max_reading: i64,
}

impl Pool {
    pub fn new(cfg: &BudgetConfig) -> Self {
        Pool {
            queued: AtomicI64::new(0),
            reading: AtomicI64::new(0),
            max_queued: to_i64(cfg.max_queued()),
            max_per_source: to_i64(cfg.max_per_source()),
            max_reading: to_i64(cfg.max_reading()),
        }
    }

    /// What every socket's queued and partly read messages hold now (`Queued`).
    pub fn queued(&self) -> i64 {
        self.queued.load(Ordering::SeqCst)
    }

    /// What messages being read hold past their sockets' read allowance now (`Reading`).
    pub fn reading(&self) -> i64 {
        self.reading.load(Ordering::SeqCst)
    }
}

fn to_i64(n: usize) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

/// One source address's part of the totals (`source`).
#[derive(Debug, Default)]
pub struct Source {
    held: AtomicI64,
    reading: AtomicI64,
}

impl Source {
    /// What this source's sockets have queued now.
    pub fn held(&self) -> i64 {
        self.held.load(Ordering::SeqCst)
    }

    /// What this source's sockets hold of the large-read pool now.
    pub fn reading(&self) -> i64 {
        self.reading.load(Ordering::SeqCst)
    }
}

/// Adds n to c unless that passes limit; c never passes limit, even for a moment (`reserve`).
fn reserve(c: &AtomicI64, n: i64, limit: i64) -> bool {
    let mut cur = c.load(Ordering::SeqCst);
    loop {
        if cur + n > limit {
            return false;
        }
        match c.compare_exchange_weak(cur, cur + n, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(_) => return true,
            Err(now) => cur = now,
        }
    }
}

/// What one socket's queue and reader charge: the relay-wide totals and its source's share (`budget`).
#[derive(Clone, Debug)]
pub struct Budget {
    pool: Arc<Pool>,
    src: Arc<Source>,
}

impl Budget {
    pub fn new(pool: Arc<Pool>, src: Arc<Source>) -> Self {
        Budget { pool, src }
    }

    /// Charges n bytes of queue to the source's share and the total, or nothing and false (`try`). A full relay
    /// ends nothing to make room: the caller's session ends.
    pub fn try_queue(&self, n: usize) -> bool {
        let n = to_i64(n);
        if !reserve(&self.src.held, n, self.pool.max_per_source) {
            return false;
        }
        if !reserve(&self.pool.queued, n, self.pool.max_queued) {
            self.src.held.fetch_sub(n, Ordering::SeqCst);
            return false;
        }
        true
    }

    /// Gives back n bytes of queue (`release`).
    pub fn release(&self, n: usize) {
        if n == 0 {
            return;
        }
        let n = to_i64(n);
        self.pool.queued.fetch_sub(n, Ordering::SeqCst);
        self.src.held.fetch_sub(n, Ordering::SeqCst);
    }

    /// Charges n bytes of large reads, or nothing and false; one source holds at most an eighth of the pool
    /// (`tryRead`).
    pub fn try_read(&self, n: usize) -> bool {
        let n = to_i64(n);
        if !reserve(&self.src.reading, n, self.pool.max_reading / 8) {
            return false;
        }
        if !reserve(&self.pool.reading, n, self.pool.max_reading) {
            self.src.reading.fetch_sub(n, Ordering::SeqCst);
            return false;
        }
        true
    }

    /// Gives back n bytes of large reads (`countRead` with -n).
    pub fn release_read(&self, n: usize) {
        if n == 0 {
            return;
        }
        let n = to_i64(n);
        self.pool.reading.fetch_sub(n, Ordering::SeqCst);
        self.src.reading.fetch_sub(n, Ordering::SeqCst);
    }
}

/// Each source's share, counted by its sockets (`Server.shares` and `source.refs`). Guarded by the server lock.
#[derive(Debug, Default)]
pub struct Shares {
    by_source: HashMap<String, (Arc<Source>, usize)>,
}

impl Shares {
    /// The source's share, held once more (`shareLocked`).
    pub fn acquire(&mut self, key: &str) -> Arc<Source> {
        let entry = self
            .by_source
            .entry(key.to_owned())
            .or_insert_with(|| (Arc::new(Source::default()), 0));
        entry.1 += 1;
        Arc::clone(&entry.0)
    }

    /// Lets go of one hold; the share goes once its last socket has.
    pub fn release(&mut self, key: &str) {
        if let Some(entry) = self.by_source.get_mut(key) {
            entry.1 -= 1;
            if entry.1 == 0 {
                self.by_source.remove(key);
            }
        }
    }

    /// Sources with sockets.
    pub fn len(&self) -> usize {
        self.by_source.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_source.is_empty()
    }
}

/// What the allocator takes for an n-byte buffer, at most: up to 32 KiB a power of two (from 8), past it whole 8 KiB
/// pages (`allocSize`). Go reserves by it before it allocates.
pub const fn alloc_size(n: usize) -> usize {
    if n <= 32 << 10 {
        let mut p = 8;
        while p < n {
            p <<= 1;
        }
        return p;
    }
    (n + 8191) & !8191
}

/// Go 1.26's small size classes (`internal/runtime/gc.SizeClassToSize`).
const GO_SIZE_CLASSES: [usize; 68] = [
    0, 8, 16, 24, 32, 48, 64, 80, 96, 112, 128, 144, 160, 176, 192, 208, 224, 240, 256, 288, 320,
    352, 384, 416, 448, 480, 512, 576, 640, 704, 768, 896, 1024, 1152, 1280, 1408, 1536, 1792,
    2048, 2304, 2688, 3072, 3200, 3456, 4096, 4864, 5376, 6144, 6528, 6784, 6912, 8192, 9472, 9728,
    10240, 10880, 12288, 13568, 14336, 16384, 18432, 19072, 20480, 21760, 24576, 27264, 28672,
    32768,
];

/// The capacity Go gives a fresh n-byte buffer (Go's `own`: `append([]byte(nil), make([]byte, n)...)`, through
/// `runtime.roundupsize` for pointer-free memory): the smallest size class that fits up to 32760 bytes, else whole
/// 8 KiB pages; 0 for an empty buffer. What a queued item or a read buffer costs is this.
pub fn go_cap(n: usize) -> usize {
    if n == 0 {
        return 0;
    }
    if n <= (32 << 10) - 8 {
        let i = GO_SIZE_CLASSES.partition_point(|&c| c < n);
        return GO_SIZE_CLASSES[i];
    }
    n.div_ceil(8192) * 8192
}

#[cfg(test)]
mod tests {
    use super::*;

    fn budget(cfg: BudgetConfig) -> (Arc<Pool>, Budget, Budget) {
        let pool = Arc::new(Pool::new(&cfg));
        let a = Budget::new(Arc::clone(&pool), Arc::new(Source::default()));
        let b = Budget::new(Arc::clone(&pool), Arc::new(Source::default()));
        (pool, a, b)
    }

    #[test]
    fn alloc_size_rounds_as_go() {
        // outq.go:122-131.
        let cases = [
            (0, 8),
            (1, 8),
            (7, 8),
            (8, 8),
            (9, 16),
            (4096, 4096),
            (4097, 8192),
            (32 << 10, 32 << 10),
            ((32 << 10) + 1, 40 << 10),
            (104 << 10, 104 << 10),
            ((1 << 20) + 1, (1 << 20) + 8192),
        ];
        for (n, want) in cases {
            assert_eq!(alloc_size(n), want, "{n}");
        }
    }

    #[test]
    fn go_cap_follows_the_go_size_classes() {
        // What Go 1.26 prints for cap(own(nil, n)).
        let cases = [
            (0, 0),
            (1, 8),
            (4, 8),
            (5, 8),
            (7, 8),
            (32, 32),
            (33, 48),
            (100, 112),
            (4096, 4096),
            (5000, 5376),
            (32760, 32768),
            (32761, 32768),
            (32768, 32768),
            (65541, 73728),
            (104 << 10, 104 << 10),
        ];
        for (n, want) in cases {
            assert_eq!(go_cap(n), want, "{n}");
        }
        // Every power of two the read buffer grows through is its own size class, so a buffer's cost is its size.
        for p in [
            8usize, 16, 32, 64, 128, 256, 512, 1024, 2048, 4096, 8192, 16384, 32768,
        ] {
            assert_eq!(go_cap(p), p);
            assert_eq!(go_cap(p), alloc_size(p));
        }
    }

    #[test]
    fn a_source_never_holds_more_than_its_share_and_the_total_never_passes_its_cap() {
        let cfg = BudgetConfig {
            max_queued: 100,
            max_queued_per_source: 60,
            max_reading: 80,
        };
        let (pool, a, b) = budget(cfg);
        assert!(a.try_queue(60));
        assert!(!a.try_queue(1), "past the source share");
        assert!(!b.try_queue(41), "past the total");
        assert!(b.try_queue(40));
        assert_eq!(pool.queued(), 100);
        a.release(60);
        b.release(40);
        assert_eq!(pool.queued(), 0);
        // One source reads at most an eighth of the large-read pool.
        assert!(a.try_read(10));
        assert!(!a.try_read(1));
        assert_eq!(pool.reading(), 10);
        a.release_read(10);
        assert_eq!(pool.reading(), 0);
    }

    #[test]
    fn shares_go_with_their_last_socket() {
        let mut shares = Shares::default();
        let one = shares.acquire("10.0.0.1");
        let again = shares.acquire("10.0.0.1");
        assert!(Arc::ptr_eq(&one, &again));
        shares.release("10.0.0.1");
        assert_eq!(shares.len(), 1);
        shares.release("10.0.0.1");
        assert!(shares.is_empty());
    }
}
