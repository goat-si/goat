//! How much of a thread to ask for at once on this connection.
//!
//! A worse measurement counts at once: a request that is too large blocks everything behind it. A better one has to repeat
//! itself. The numbers are proposals from the slow network blueprint and were not measured on phones.

/// Size of the first request for a thread, from the smallest up.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum LinkTier {
    Minimal,
    Slow,
    #[default]
    Normal,
    Fast,
}

impl LinkTier {
    /// Bytes of log lines to ask for, before compression.
    pub fn page_bytes(self) -> u32 {
        match self {
            LinkTier::Minimal => 16 * 1024,
            LinkTier::Slow => 32 * 1024,
            LinkTier::Normal => 64 * 1024,
            LinkTier::Fast => 256 * 1024,
        }
    }

    fn one_up(self) -> Self {
        match self {
            LinkTier::Minimal => LinkTier::Slow,
            LinkTier::Slow => LinkTier::Normal,
            LinkTier::Normal | LinkTier::Fast => LinkTier::Fast,
        }
    }
}

/// Good answers in a row before a step up, and how long a tier lasts at least before one.
pub const GOOD_ANSWERS_TO_STEP_UP: u32 = 3;
pub const HOLD_BEFORE_STEP_UP_MS: u64 = 30_000;
/// A smaller answer says nothing about throughput.
pub const MIN_THROUGHPUT_BYTES: u64 = 8 * 1024;

/// What the system and the transport say about the path.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LinkPath {
    pub is_relayed: bool,
    /// Expensive or metered, such as mobile data or a hotspot.
    pub is_metered: bool,
    /// The person asked the system to save data (Low Data Mode, Data Saver).
    pub is_constrained: bool,
}

impl LinkPath {
    fn best_tier(self) -> LinkTier {
        if self.is_constrained {
            LinkTier::Slow
        } else if self.is_relayed || self.is_metered {
            LinkTier::Normal
        } else {
            LinkTier::Fast
        }
    }
}

/// One answered request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LinkSample {
    /// Bytes that crossed the network for the answer.
    pub bytes: u64,
    /// From sending the request to the last byte of the answer.
    pub elapsed_ms: u64,
    /// Round trip of a small message on the same connection, when one was measured.
    pub round_trip_ms: Option<u64>,
}

impl LinkSample {
    /// The best tier this answer speaks for. An answer too small to measure throughput never speaks for Fast.
    fn tier(self) -> LinkTier {
        let by_round_trip = match self.round_trip_ms {
            Some(ms) if ms > 1_500 => LinkTier::Minimal,
            Some(ms) if ms > 600 => LinkTier::Slow,
            Some(ms) if ms > 250 => LinkTier::Normal,
            _ => LinkTier::Fast,
        };
        let by_throughput = if self.bytes < MIN_THROUGHPUT_BYTES {
            LinkTier::Normal
        } else {
            let transfer_ms = self
                .elapsed_ms
                .saturating_sub(self.round_trip_ms.unwrap_or(0))
                .max(1);
            match self.bytes.saturating_mul(1_000) / transfer_ms / 1_024 {
                0..16 => LinkTier::Minimal,
                16..64 => LinkTier::Slow,
                64..256 => LinkTier::Normal,
                _ => LinkTier::Fast,
            }
        };
        by_round_trip.min(by_throughput)
    }
}

/// The tier of one connection. Start a new one, or call [Self::network_changed], when the network changes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LinkQuality {
    tier: LinkTier,
    path: LinkPath,
    /// When the tier was entered. Set by the first event.
    since_ms: Option<u64>,
    good_answers: u32,
    timeouts: u32,
}

impl LinkQuality {
    pub fn new(path: LinkPath) -> Self {
        LinkQuality {
            tier: LinkTier::default().min(path.best_tier()),
            path,
            ..Self::default()
        }
    }

    pub fn tier(&self) -> LinkTier {
        self.tier
    }

    pub fn answered(&mut self, sample: LinkSample, now_ms: u64) -> LinkTier {
        self.timeouts = 0;
        let since = *self.since_ms.get_or_insert(now_ms);
        let measured = sample.tier().min(self.path.best_tier());
        if measured <= self.tier {
            self.good_answers = 0;
            self.enter(measured, now_ms);
        } else {
            self.good_answers += 1;
            if self.good_answers >= GOOD_ANSWERS_TO_STEP_UP
                && now_ms.saturating_sub(since) >= HOLD_BEFORE_STEP_UP_MS
            {
                self.enter(self.tier.one_up(), now_ms);
            }
        }
        self.tier
    }

    /// A request got no answer in time. One means Slow, a second one without an answer in between Minimal.
    pub fn timed_out(&mut self, now_ms: u64) -> LinkTier {
        self.timeouts = self.timeouts.saturating_add(1);
        self.good_answers = 0;
        let measured = if self.timeouts >= 2 {
            LinkTier::Minimal
        } else {
            LinkTier::Slow
        };
        self.enter(self.tier.min(measured), now_ms);
        self.tier
    }

    /// The same connection got other properties. A stricter path counts at once. A better one only lifts the limit.
    pub fn path_changed(&mut self, path: LinkPath, now_ms: u64) -> LinkTier {
        self.path = path;
        self.enter(self.tier.min(path.best_tier()), now_ms);
        self.tier
    }

    /// Another network: nothing measured before counts.
    pub fn network_changed(&mut self, path: LinkPath) -> LinkTier {
        *self = Self::new(path);
        self.tier
    }

    fn enter(&mut self, tier: LinkTier, now_ms: u64) {
        if tier != self.tier {
            self.tier = tier;
            self.since_ms = Some(now_ms);
            self.good_answers = 0;
        }
    }
}
