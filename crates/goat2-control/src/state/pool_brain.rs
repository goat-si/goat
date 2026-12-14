//! The Pool's brain (W2-Pool-2, S1c-2): which machine's main bot may answer the person now.
//!
//! The Pool's main bot lives on one machine (W2-Pool-1, [`super::PoolMain`]), but a machine sleeps.
//! The brain is a lease in the record, [`PoolBrainLease`], held by one logged-in (non-worker)
//! machine at a time; only its holder's main bot may reply or dispatch, and only after
//! [`crate::ControlNode::check_brain_fence`] confirmed its fence through a quorum.
//!
//! - [`Command::PoolBrainAcquire`] is a compare-and-set: it grants the lease when none is held or
//!   the held one has expired (a new `lease_seq`, one above the last, and a new `fence`, the
//!   entry's token), renews it for its live holder (same `lease_seq` and `fence`), and answers the
//!   live holder to anyone else. A grant after a lapse is a new lease even for the same machine,
//!   so a fence a check once found expired never becomes live again.
//! - A worker or headless machine (`pool/worker/<machine>` in desired state, [`pool_worker_key`])
//!   is never a candidate: its acquire and a primary set naming it are refused.
//! - [`Command::PoolPrimarySet`] names the primary computer (the machine that should hold the brain
//!   while awake) or `None` for Auto: the machine of the Pool's main bot, where its conversation
//!   lives ([`ControlState::pool_primary`]). When the primary asks while another machine holds a
//!   live lease, the lease records `hand_back_to`; its holder's renewals stop extending it, so it
//!   lapses within one ttl and the primary takes it. In-flight work of the stand-in keeps its fence
//!   until then, and for one ttl after it lapsed the next grant is reserved for the primary.
//! - [`Command::PoolBrainCheck`] answers whether `fence` is still the live lease of `machine`
//!   with at least `margin_ms` left, at the entry's time. Committed, so no later failover can
//!   revive what it found expired, and the margin covers the time between the answer and the
//!   reply it allows (nobody else can be granted the lease before it runs out).
//!
//! Time. Leases run on the record's clock (the leaders' stamps), so the margin holds only while
//! that clock runs at real-time pace. Two rules enforce it instead of assuming it:
//! - Every acquire and check carries the requester's own clock (`wall_ms`); one that differs from
//!   the record's by more than [`MAX_BRAIN_SKEW_MS`] is refused (no grant, never live). A leader
//!   whose clock jumped ahead therefore grants nothing and confirms nothing to a machine with a
//!   right clock, and a machine with a wrong clock neither takes the brain nor answers with it.
//! - A new leader extends a brain lease that was live at the last committed stamp by a full ttl
//!   of its own clock (`brain_term_grace`), whatever its clock says, so a failover never ends it
//!   early. (A takeover may come up to one ttl later than with the other leases' grace.)
//! - Taking the brain over from another machine is two-phase: the first acquire after the lease
//!   lapsed only records [`PendingTakeover`]; the grant comes on a later acquire of the same
//!   machine that says it has waited (`waited_ms`) a full ttl on its monotonic clock since the
//!   record's answer showed its pending takeover. A monotonic clock does not jump forward (it
//!   stops while the machine sleeps, which only lengthens the wait), so no wall-clock jump, the
//!   leader's own included and however many, shortens the wait. The old holder's last live
//!   confirmation committed before that answer (a check committed after it reads the lease on a
//!   clock already past its end) and lasts less than one ttl from before it was sent, so it has
//!   ended before the grant. The old holder taking its own lapsed lease back, or a first grant,
//!   needs no wait.
//!
//! The holder turns a live answer into a local deadline ([`crate::node::BrainFence`]
//! `checked_at_ms`): the time the lease had left minus the margin, counted from before it asked.
//!
//! These commands are entry format 3 ([`POOL_BRAIN_ENTRY_VERSION`]): a W2-Pool-1 build applies
//! format 2 and would skip them, so they are written only while every voter has recorded format 3
//! (the same gate as format 2, `ControlNode::propose_from`).

use serde::{Deserialize, Serialize};

use super::{
    Command, ControlState, MAX_METADATA_STRING_BYTES, MachineId, PoolRefusal, Response,
    json_str_len, pool,
};

/// Entry format of the brain commands.
pub const POOL_BRAIN_ENTRY_VERSION: u16 = 3;

/// The longest brain lease a holder may ask for (ten minutes): a holder that vanishes holds the
/// main bot's replies for at most this long.
pub const MAX_BRAIN_TTL_MS: u64 = 10 * 60 * 1000;

/// The most a requester's clock may differ from the record's for a brain grant or a live answer
/// (network delay included). A check's margin must be at least twice this.
pub const MAX_BRAIN_SKEW_MS: u64 = 2_000;

fn skewed(wall_ms: u64, now: u64) -> bool {
    wall_ms.abs_diff(now) > MAX_BRAIN_SKEW_MS
}

/// Desired-state key by which a worker or headless machine says it never holds the brain
/// (format-1 `DesiredSet`, spec `"1"`).
pub fn pool_worker_key(machine: &str) -> String {
    format!("pool/worker/{machine}")
}

/// The Pool's brain lease: who may answer for the main bot until `expires_at_ms` (record clock).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoolBrainLease {
    pub holder_machine: MachineId,
    /// The holder's node when it was granted (for status; the machine is the holder).
    pub holder_node: u64,
    /// One more than the previous grant's; a renewal keeps it.
    pub lease_seq: u64,
    /// Token of the granting entry (`ControlState::token`); a renewal keeps it.
    pub fence: u64,
    pub ttl_ms: u64,
    pub acquired_at_ms: u64,
    pub expires_at_ms: u64,
    /// The primary computer asked for the brain while this lease was live: renewals no longer
    /// extend it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hand_back_to: Option<MachineId>,
    /// Another machine asked for the lapsed lease; it is granted a ttl of its clock later.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_takeover: Option<PendingTakeover>,
}

/// A takeover waiting out one ttl of the requester's own clock (see the module docs).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingTakeover {
    pub machine: MachineId,
    /// The requester's clock at its first ask (another machine's pending takeover gives way two
    /// ttls after it).
    pub since_wall_ms: u64,
}

impl PoolBrainLease {
    /// Live at record time `now`.
    pub fn live_at(&self, now: u64) -> bool {
        now < self.expires_at_ms
    }
}

pub(super) fn brain_bytes(l: &PoolBrainLease) -> usize {
    json_str_len(&l.holder_machine)
        .saturating_add(l.hand_back_to.as_deref().map_or(0, json_str_len))
        .saturating_add(
            l.pending_takeover
                .as_ref()
                .map_or(0, |p| json_str_len(&p.machine).saturating_add(64)),
        )
        .saturating_add(224)
}

pub(super) fn primary_bytes(machine: &str) -> usize {
    json_str_len(machine).saturating_add(24)
}

impl Command {
    /// A brain command (entry format [`POOL_BRAIN_ENTRY_VERSION`]).
    pub(super) fn is_brain(&self) -> bool {
        matches!(
            self,
            Self::PoolBrainAcquire { .. }
                | Self::PoolBrainCheck { .. }
                | Self::PoolPrimarySet { .. }
        )
    }
}

/// The fields of a [`Command::PoolBrainAcquire`].
pub(super) struct BrainAsk<'a> {
    pub machine: &'a str,
    pub node: u64,
    pub ttl_ms: u64,
    pub wall_ms: u64,
    pub waited_ms: u64,
}

impl ControlState {
    /// Whether `machine` said it is a worker or headless machine (never a brain candidate).
    pub fn pool_is_worker(&self, machine: &str) -> bool {
        self.desired
            .get(&pool_worker_key(machine))
            .is_some_and(|d| d.spec_json.trim() == "1")
    }

    /// The primary computer in effect: the one set, else (Auto) the Pool main bot's machine.
    pub fn pool_primary(&self) -> Option<&str> {
        self.pool
            .primary_machine
            .as_deref()
            .or_else(|| self.pool.main.as_ref().map(|m| m.machine.as_str()))
    }

    /// The newest entry format the Pool state needs every voter to apply (1 when unused).
    pub fn pool_entry_version(&self) -> u16 {
        if self.lineage.is_auto() {
            return super::HUB_ENTRY_VERSION;
        }
        let p = &self.pool;
        if p.brain_lease.is_some() || p.primary_machine.is_some() {
            POOL_BRAIN_ENTRY_VERSION
        } else if p.main.is_some() || !p.members.is_empty() {
            pool::POOL_ENTRY_VERSION
        } else {
            1
        }
    }

    fn brain_field_refusal(&self, machine: &str) -> Option<Response> {
        if machine.len() > MAX_METADATA_STRING_BYTES {
            return Some(Response::PayloadTooLarge {
                max_bytes: MAX_METADATA_STRING_BYTES,
                actual_bytes: machine.len(),
            });
        }
        if machine.trim().is_empty() {
            return Some(Response::PoolRefused {
                reason: PoolRefusal::BadField,
            });
        }
        self.pool_is_worker(machine)
            .then_some(Response::PoolRefused {
                reason: PoolRefusal::Worker,
            })
    }

    /// [`Command::PoolBrainAcquire`] (see the module docs).
    pub(super) fn pool_brain_acquire(
        &mut self,
        index: u64,
        now: u64,
        ask: BrainAsk<'_>,
    ) -> Response {
        let BrainAsk {
            machine,
            node,
            ttl_ms,
            wall_ms,
            waited_ms,
        } = ask;
        if let Some(refused) = self.brain_field_refusal(machine) {
            return refused;
        }
        if ttl_ms == 0 || ttl_ms > MAX_BRAIN_TTL_MS {
            return Response::PoolRefused {
                reason: PoolRefusal::BadField,
            };
        }
        if skewed(wall_ms, now) {
            return Response::PoolRefused {
                reason: PoolRefusal::ClockSkew,
            };
        }
        let primary = self.pool_primary().map(str::to_owned);
        let old_bytes = self.pool.brain_lease.as_ref().map_or(0, brain_bytes);
        if let Some(lease) = self.pool.brain_lease.as_mut()
            && lease.live_at(now)
        {
            if lease.holder_machine == machine {
                // Handing back: the lease runs out as it is, the primary takes it then.
                if lease.hand_back_to.is_none() {
                    lease.ttl_ms = ttl_ms;
                    lease.expires_at_ms = lease.expires_at_ms.max(now.saturating_add(ttl_ms));
                }
                return Response::PoolBrain {
                    lease: lease.clone(),
                    granted: true,
                };
            }
            let mut answer = lease.clone();
            if primary.as_deref() == Some(machine) && answer.hand_back_to.is_none() {
                let mut asked = answer;
                asked.hand_back_to = Some(machine.to_owned());
                let added = brain_bytes(&asked).saturating_sub(old_bytes);
                if let Some(full) = self.check_budget(added) {
                    return full;
                }
                self.pool.brain_lease = Some(asked.clone());
                self.adjust_budget(added, 0);
                answer = asked;
            }
            return Response::PoolBrain {
                lease: answer,
                granted: false,
            };
        }
        // A lapsed lease that was being handed back stays the primary's while its takeover runs
        // (two ttls: the ask, then the wait).
        if let Some(lease) = &self.pool.brain_lease
            && let Some(to) = &lease.hand_back_to
            && to != machine
            && now < lease.expires_at_ms.saturating_add(2 * lease.ttl_ms)
        {
            return Response::PoolBrain {
                lease: lease.clone(),
                granted: false,
            };
        }
        // Taking over from another machine waits one ttl of the requester's monotonic clock.
        if let Some(lease) = &self.pool.brain_lease
            && lease.holder_machine != machine
        {
            let ttl = lease.ttl_ms;
            let ready = match &lease.pending_takeover {
                Some(p) if p.machine == machine => waited_ms >= ttl,
                // Another machine's takeover that never came back for its grant gives way.
                Some(p) if wall_ms < p.since_wall_ms.saturating_add(2 * ttl) => {
                    return Response::PoolBrain {
                        lease: lease.clone(),
                        granted: false,
                    };
                }
                _ => false,
            };
            if !ready {
                let mut waiting = lease.clone();
                if waiting
                    .pending_takeover
                    .as_ref()
                    .is_none_or(|p| p.machine != machine)
                {
                    waiting.pending_takeover = Some(PendingTakeover {
                        machine: machine.to_owned(),
                        since_wall_ms: wall_ms,
                    });
                }
                let (new, old) = (brain_bytes(&waiting), old_bytes);
                if let Some(full) = self.check_budget(new.saturating_sub(old)) {
                    return full;
                }
                self.pool.brain_lease = Some(waiting.clone());
                self.adjust_budget(new, old);
                return Response::PoolBrain {
                    lease: waiting,
                    granted: false,
                };
            }
        }
        let lease = PoolBrainLease {
            holder_machine: machine.to_owned(),
            holder_node: node,
            lease_seq: self
                .pool
                .brain_lease
                .as_ref()
                .map_or(1, |l| l.lease_seq.saturating_add(1)),
            fence: index,
            ttl_ms,
            acquired_at_ms: now,
            expires_at_ms: now.saturating_add(ttl_ms),
            hand_back_to: None,
            pending_takeover: None,
        };
        let new_bytes = brain_bytes(&lease);
        if let Some(full) = self.check_budget(new_bytes.saturating_sub(old_bytes)) {
            return full;
        }
        self.pool.brain_lease = Some(lease.clone());
        self.adjust_budget(new_bytes, old_bytes);
        Response::PoolBrain {
            lease,
            granted: true,
        }
    }

    /// [`Command::PoolBrainCheck`]: `fence` is `machine`'s live lease with `margin_ms` to spare.
    pub(super) fn pool_brain_check(
        &self,
        now: u64,
        machine: &str,
        fence: u64,
        margin_ms: u64,
        wall_ms: u64,
    ) -> Response {
        let lease = self.pool.brain_lease.clone();
        let live = (!self.lineage.is_auto()
            || self
                .hub
                .as_ref()
                .is_some_and(|h| h.ready() && h.owner == machine && !self.pool_is_worker(machine)))
            && !skewed(wall_ms, now)
            && lease.as_ref().is_some_and(|l| {
                l.holder_machine == machine
                    && l.fence == fence
                    && now.saturating_add(margin_ms) < l.expires_at_ms
            });
        Response::PoolBrainFence {
            live,
            lease,
            checked_at_ms: now,
        }
    }

    /// [`Command::PoolPrimarySet`]: the primary computer, or Auto (`None`).
    pub(super) fn pool_primary_set(&mut self, machine: Option<&str>) -> Response {
        if let Some(m) = machine
            && let Some(refused) = self.brain_field_refusal(m)
        {
            return refused;
        }
        let old = self
            .pool
            .primary_machine
            .as_deref()
            .map_or(0, primary_bytes);
        let new = machine.map_or(0, primary_bytes);
        if let Some(full) = self.check_budget(new.saturating_sub(old)) {
            return full;
        }
        self.pool.primary_machine = machine.map(str::to_owned);
        self.adjust_budget(new, old);
        // A hand-back asked by a machine that is no longer the primary is void.
        let primary = self.pool_primary().map(str::to_owned);
        if let Some(lease) = self.pool.brain_lease.as_mut()
            && lease.hand_back_to.is_some()
            && lease.hand_back_to != primary
        {
            let before = brain_bytes(lease);
            lease.hand_back_to = None;
            let after = brain_bytes(lease);
            self.adjust_budget(after, before);
        }
        Response::PoolPrimary {
            machine: self.pool.primary_machine.clone(),
        }
    }

    /// Lease grace for the brain after a failover: a lease live at the last committed stamp gets a
    /// full ttl from the new leader's first entry, however far its clock is ahead (see the module
    /// docs; the other leases also look back `leaderless_ms` from the new clock).
    pub(super) fn brain_term_grace(&mut self, last_stamp: u64, now: u64) {
        if let Some(l) = self.pool.brain_lease.as_mut()
            && l.expires_at_ms > last_stamp
        {
            l.expires_at_ms = l.expires_at_ms.max(now.saturating_add(l.ttl_ms));
        }
    }
}
