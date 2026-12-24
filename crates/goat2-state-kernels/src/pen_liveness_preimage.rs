//! When a Pen link counts as dead, and who may take over a publisher's uplink.
//!
//! [LivenessClock] counts from the first unanswered probe and leaves out local pauses (sleep, a stopped VM), so a paused
//! machine never drops a healthy link. [UplinkSlot] lets a bound uplink be replaced only by a caller that proved the same
//! commitment. The caller hashes tokens and compares digests in constant time; this module only sees the result of `same`.

/// How long a probe may stay unanswered, in nanoseconds.
pub const PONG_TIMEOUT_NS: u64 = 3_000_000_000;
/// A jump of at least this between two ticks is a local pause, in nanoseconds.
pub const STALL_THRESHOLD_NS: u64 = 1_000_000_000;

/// What one [LivenessClock::tick] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tick {
    Alive,
    /// The machine paused since the last tick. The time does not count.
    Stalled,
    Dead,
}

/// Counts unanswered time since the first probe without a pong. The caller's monotonic clock must not go back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LivenessClock {
    timeout_ns: u64,
    stall_ns: u64,
    anchored: bool,
    mono_ns: u64,
    wall_ns: u64,
    unanswered_ns: u64,
}

impl LivenessClock {
    /// Zero settings fall back to the defaults: a zero stall threshold would leave out every tick.
    pub const fn new(timeout_ns: u64, stall_ns: u64) -> Self {
        Self {
            timeout_ns: if timeout_ns == 0 {
                PONG_TIMEOUT_NS
            } else {
                timeout_ns
            },
            stall_ns: if stall_ns == 0 {
                STALL_THRESHOLD_NS
            } else {
                stall_ns
            },
            anchored: false,
            mono_ns: 0,
            wall_ns: 0,
            unanswered_ns: 0,
        }
    }

    /// Starts counting. A probe sent while an older one is unanswered changes nothing.
    pub const fn on_probe_sent(&mut self, mono_ns: u64, wall_ns: u64) {
        if !self.anchored {
            self.anchored = true;
            self.unanswered_ns = 0;
            self.see(mono_ns, wall_ns);
        }
    }

    /// The matching pong arrived.
    pub const fn on_pong(&mut self, mono_ns: u64, wall_ns: u64) {
        self.anchored = false;
        self.unanswered_ns = 0;
        self.see(mono_ns, wall_ns);
    }

    pub const fn tick(&mut self, mono_ns: u64, wall_ns: u64) -> Tick {
        let mono_step = mono_ns.saturating_sub(self.mono_ns);
        // A wall clock that steps back is a correction, not a pause.
        let wall_step = wall_ns.saturating_sub(self.wall_ns);
        self.see(mono_ns, wall_ns);
        if !self.anchored {
            return Tick::Alive;
        }
        if mono_step >= self.stall_ns || wall_step >= self.stall_ns {
            return Tick::Stalled;
        }
        self.unanswered_ns = self.unanswered_ns.saturating_add(mono_step);
        if self.unanswered_ns >= self.timeout_ns {
            Tick::Dead
        } else {
            Tick::Alive
        }
    }

    const fn see(&mut self, mono_ns: u64, wall_ns: u64) {
        self.mono_ns = mono_ns;
        self.wall_ns = wall_ns;
    }

    pub const fn anchored(&self) -> bool {
        self.anchored
    }

    pub const fn unanswered_ns(&self) -> u64 {
        self.unanswered_ns
    }

    /// The monotonic and wall time of the last event that moved the clock.
    pub const fn last_seen_ns(&self) -> (u64, u64) {
        (self.mono_ns, self.wall_ns)
    }

    pub const fn timeout_ns(&self) -> u64 {
        self.timeout_ns
    }

    pub const fn stall_ns(&self) -> u64 {
        self.stall_ns
    }
}

const TOKEN_PREFIX: &[u8] = b"rt-";
const TOKEN_BODY_MIN: usize = 16;
const TOKEN_BODY_MAX: usize = 256;

/// Whether `token` is `rt-` and 16 to 256 URL-safe characters.
pub fn valid_route_token(token: &[u8]) -> bool {
    token.strip_prefix(TOKEN_PREFIX).is_some_and(|body| {
        (TOKEN_BODY_MIN..=TOKEN_BODY_MAX).contains(&body.len())
            && body
                .iter()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
    })
}

/// The commitment an entitlement names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entitled<'a, C> {
    /// The entitlement names none.
    Open,
    Commitment(&'a C),
    /// It names one that cannot be read, so nobody matches it.
    Malformed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteRefusal {
    TokenRequired,
    WrongPreimage,
}

/// Stage 1, before a connection takes a slot: the presented commitment must match every one that applies.
pub fn admit_upgrade<C>(
    presented: Option<&C>,
    token_required: bool,
    entitled: Entitled<'_, C>,
    active: Option<&C>,
    same: impl Fn(&C, &C) -> bool,
) -> Result<(), RouteRefusal> {
    if presented.is_none() && token_required {
        return Err(RouteRefusal::TokenRequired);
    }
    let matches = |want: &C| presented.is_some_and(|got| same(got, want));
    let entitled_ok = match entitled {
        Entitled::Open => true,
        Entitled::Commitment(want) => matches(want),
        Entitled::Malformed => false,
    };
    if entitled_ok && active.is_none_or(matches) {
        Ok(())
    } else {
        Err(RouteRefusal::WrongPreimage)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Takeover {
    First,
    /// The uplink that held the slot must be closed.
    Replaced,
}

/// The one live uplink of a node and the commitment it bound, if any.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UplinkSlot<C> {
    live: bool,
    bound: Option<C>,
}

impl<C> Default for UplinkSlot<C> {
    fn default() -> Self {
        Self::new()
    }
}

impl<C> UplinkSlot<C> {
    pub const fn new() -> Self {
        Self {
            live: false,
            bound: None,
        }
    }

    /// Stage 2, under the room lock: an authenticated uplink takes the slot unless the live one is bound to another
    /// commitment. A refusal leaves the live uplink in place.
    pub fn authenticate(
        &mut self,
        presented: Option<C>,
        same: impl Fn(&C, &C) -> bool,
    ) -> Result<Takeover, RouteRefusal> {
        if let Some(want) = &self.bound
            && !presented.as_ref().is_some_and(|got| same(got, want))
        {
            return Err(RouteRefusal::WrongPreimage);
        }
        let taken = if self.live {
            Takeover::Replaced
        } else {
            Takeover::First
        };
        self.live = true;
        self.bound = presented;
        Ok(taken)
    }

    /// The live uplink closed.
    pub fn release(&mut self) {
        self.live = false;
        self.bound = None;
    }

    pub const fn is_live(&self) -> bool {
        self.live
    }

    pub const fn commitment(&self) -> Option<&C> {
        self.bound.as_ref()
    }
}

#[cfg(kani)]
#[path = "proofs/pen_liveness_preimage.rs"]
mod proofs;
