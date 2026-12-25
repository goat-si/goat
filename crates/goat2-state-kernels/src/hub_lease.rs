//! Which machine is the Hub: one lease with a fence, a two-step takeover and hand-back to the primary machine.
//!
//! Two clocks matter. The lease ends on the record clock (`now_ms`), which may jump ahead when the leader changes. A
//! holder acts on a [HubLease::check] answer for that long on its own clock. So another machine gets the lease only after it
//! waited `takeover_wait_ms` on its own monotonic clock, counted from an answer that showed this very lease lapsed. That wait
//! is never shorter than any answer the current holder may still act on.
//!
//! The caller supplies fences that grow with every command (the log index), and in automatic mode checks that the holder
//! still owns the Hub.

/// The longest lease a machine may ask for.
pub const MAX_TTL_MS: u64 = 10 * 60 * 1000;
/// The most a requester's clock may differ from the record clock.
pub const MAX_SKEW_MS: u64 = 2_000;

/// How long a machine waited for a takeover, and the fence of the lapsed lease it timed the wait against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Waited {
    pub fence: u64,
    pub ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ask<M> {
    pub machine: M,
    pub ttl_ms: u64,
    /// The requester's own clock.
    pub wall_ms: u64,
    pub waited: Option<Waited>,
    /// False for a worker or headless machine.
    pub eligible: bool,
    /// Whether the machine is the primary one.
    pub primary: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending<M> {
    pub machine: M,
    pub since_wall_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lease<M> {
    pub holder: M,
    /// One more with every grant. A renewal keeps it.
    pub seq: u64,
    /// Grows with every grant. A renewal keeps it.
    pub fence: u64,
    pub ttl_ms: u64,
    /// How long another machine waits after the lease lapsed: the longest time asked for since this holder took over.
    pub takeover_wait_ms: u64,
    pub expires_at_ms: u64,
    /// The primary machine asked for the lease, so renewals no longer extend it.
    pub hand_back_to: Option<M>,
    pub pending: Option<Pending<M>>,
}

impl<M> Lease<M> {
    pub const fn live_at(&self, now_ms: u64) -> bool {
        now_ms < self.expires_at_ms
    }

    /// The hand-back reserve and the time after which an abandoned takeover gives way.
    const fn two_waits(&self) -> u64 {
        self.takeover_wait_ms.saturating_mul(2)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// A new lease with a new fence.
    Granted,
    /// The asker already holds the live lease.
    Renewed,
    /// Another machine holds it, or the takeover still waits.
    Held,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeaseRefusal {
    Ineligible,
    BadTtl,
    ClockSkew,
    /// The new fence is not above the last one.
    StaleFence,
    SequenceExhausted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HubLease<M> {
    clock_ms: u64,
    lease: Option<Lease<M>>,
}

impl<M> Default for HubLease<M> {
    fn default() -> Self {
        Self::new()
    }
}

impl<M> HubLease<M> {
    pub const fn new() -> Self {
        Self {
            clock_ms: 0,
            lease: None,
        }
    }

    pub const fn lease(&self) -> Option<&Lease<M>> {
        self.lease.as_ref()
    }

    /// The highest record time seen.
    pub const fn clock_ms(&self) -> u64 {
        self.clock_ms
    }

    /// Time only moves ahead, so a lapsed lease never becomes live through an older stamp.
    fn observe(&mut self, now_ms: u64) -> u64 {
        self.clock_ms = self.clock_ms.max(now_ms);
        self.clock_ms
    }
}

impl<M: Clone + Eq> HubLease<M> {
    /// Asks for the lease at record time `now_ms`. A refusal changes nothing but the clock.
    pub fn acquire(
        &mut self,
        now_ms: u64,
        fence: u64,
        ask: Ask<M>,
    ) -> Result<Outcome, LeaseRefusal> {
        let now = self.observe(now_ms);
        if !ask.eligible {
            return Err(LeaseRefusal::Ineligible);
        }
        if ask.ttl_ms == 0 || ask.ttl_ms > MAX_TTL_MS {
            return Err(LeaseRefusal::BadTtl);
        }
        if ask.wall_ms.abs_diff(now) > MAX_SKEW_MS {
            return Err(LeaseRefusal::ClockSkew);
        }
        let expires_at_ms = now.saturating_add(ask.ttl_ms);
        let (last_fence, last_seq, takeover_wait_ms) = match &mut self.lease {
            None => (None, 0, ask.ttl_ms),
            Some(lease) if lease.live_at(now) => {
                if lease.holder != ask.machine {
                    if ask.primary && lease.hand_back_to.is_none() {
                        lease.hand_back_to = Some(ask.machine);
                    }
                    return Ok(Outcome::Held);
                }
                if lease.hand_back_to.is_none() {
                    lease.ttl_ms = ask.ttl_ms;
                    lease.takeover_wait_ms = lease.takeover_wait_ms.max(ask.ttl_ms);
                    lease.expires_at_ms = lease.expires_at_ms.max(expires_at_ms);
                }
                return Ok(Outcome::Renewed);
            }
            Some(lease) => {
                let reserved = lease
                    .hand_back_to
                    .as_ref()
                    .is_some_and(|to| *to != ask.machine)
                    && now < lease.expires_at_ms.saturating_add(lease.two_waits());
                if reserved {
                    return Ok(Outcome::Held);
                }
                let own = lease.holder == ask.machine;
                if !own && !takeover_ready(lease, &ask) {
                    return Ok(Outcome::Held);
                }
                // Earlier answers to this holder may still run, so its wait never shrinks.
                let wait = if own {
                    lease.takeover_wait_ms.max(ask.ttl_ms)
                } else {
                    ask.ttl_ms
                };
                (Some(lease.fence), lease.seq, wait)
            }
        };
        if last_fence.is_some_and(|last| fence <= last) {
            return Err(LeaseRefusal::StaleFence);
        }
        let seq = last_seq
            .checked_add(1)
            .ok_or(LeaseRefusal::SequenceExhausted)?;
        self.lease = Some(Lease {
            holder: ask.machine,
            seq,
            fence,
            ttl_ms: ask.ttl_ms,
            takeover_wait_ms,
            expires_at_ms,
            hand_back_to: None,
            pending: None,
        });
        Ok(Outcome::Granted)
    }

    /// How long `machine` may act on `fence`, counted from before it asked; None when it may not.
    pub fn check(
        &mut self,
        now_ms: u64,
        machine: &M,
        fence: u64,
        margin_ms: u64,
        wall_ms: u64,
    ) -> Option<u64> {
        let now = self.observe(now_ms);
        let lease = self.lease.as_ref()?;
        if lease.holder != *machine || lease.fence != fence || wall_ms.abs_diff(now) > MAX_SKEW_MS {
            return None;
        }
        lease
            .expires_at_ms
            .saturating_sub(now)
            .checked_sub(margin_ms)
            .filter(|left| *left > 0)
    }

    /// The first entry of a new leader: a lease that was live at the last stamp gets its full time from `now_ms`.
    pub fn term_grace(&mut self, now_ms: u64) {
        let last = self.clock_ms;
        let now = self.observe(now_ms);
        if let Some(lease) = &mut self.lease
            && lease.live_at(last)
        {
            lease.expires_at_ms = lease.expires_at_ms.max(now.saturating_add(lease.ttl_ms));
        }
    }

    /// The primary machine changed: a hand-back to any other machine is void.
    pub fn set_primary(&mut self, primary: Option<&M>) {
        if let Some(lease) = &mut self.lease
            && lease.hand_back_to.as_ref() != primary
        {
            lease.hand_back_to = None;
        }
    }
}

/// Whether `ask` finished the wait for the lapsed `lease`. The first ask records it as pending.
fn takeover_ready<M: Clone + Eq>(lease: &mut Lease<M>, ask: &Ask<M>) -> bool {
    match &lease.pending {
        Some(p) if p.machine == ask.machine => ask
            .waited
            .is_some_and(|w| w.fence == lease.fence && w.ms >= lease.takeover_wait_ms),
        Some(p) if ask.wall_ms < p.since_wall_ms.saturating_add(lease.two_waits()) => false,
        _ => {
            lease.pending = Some(Pending {
                machine: ask.machine.clone(),
                since_wall_ms: ask.wall_ms,
            });
            false
        }
    }
}

#[cfg(kani)]
#[path = "proofs/hub_lease.rs"]
mod proofs;
