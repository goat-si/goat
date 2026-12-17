//! Owner generations (Go `session_pool.go` "Owner generations").
//!
//! An owner is a phone key reference: the opaque label the app stores a phone key under (the signed-in account's key),
//! never key material. Work made with that key carries the generation it read before it read the key. Signing the
//! account out deletes the key and then commits the owner's retirement (one atomic increment): from then on every check
//! refuses older generations (a tag, a pool acquire, a dial before the network and before its confirmation, a hand-over,
//! an idle reuse, a media route's registration, lookup and stream start). [OwnerRegistry::sweep] then stops what
//! already runs. Untagged work (a self-paired key is never tagged) is never touched.
//!
//! The generation only grows, so a stale generation's late close, release or sweep can never reach a newer
//! generation's sessions: those live under a different pool key and media route.

use super::{Cancel, lock};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use thiserror::Error;

/// Owner names in a registry (the account's key reference uses one).
pub const MAX_OWNERS: usize = 16;
/// Tagged operations of one owner at a time; a tag beyond it is refused, never evicted.
pub const MAX_OWNER_OPS: usize = 256;
pub const MAX_OWNER_NAME_LEN: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum OwnerError {
    /// The generation is not current (or the name is invalid, or was never seen): the work fails closed.
    #[error("svc: this phone key was signed out")]
    Retired,
    #[error("svc: too many requests for this phone key")]
    Busy,
}

/// One owner name and its generation.
pub struct Owner {
    name: String,
    generation: AtomicU64,
    ops: Mutex<HashMap<u64, (u64, Cancel)>>,
}

impl std::fmt::Debug for Owner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Owner")
            .field("generation", &self.generation())
            .finish_non_exhaustive()
    }
}

impl Owner {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    pub fn is_current(&self, generation: u64) -> bool {
        self.generation() == generation
    }
}

/// Stops an owner's older generations in one subsystem (the HTTP pool, a media proxy).
pub trait OwnerSweeper: Send + Sync {
    /// Stops every piece of work of `owner` with a generation below `below` and returns how many it stopped.
    fn sweep_owner(&self, owner: &Arc<Owner>, below: u64) -> usize;
}

/// The owners of one phone process. Entries are never removed (at most [MAX_OWNERS]).
#[derive(Default)]
pub struct OwnerRegistry {
    owners: Mutex<HashMap<String, Arc<Owner>>>,
    sweepers: Mutex<Vec<Weak<dyn OwnerSweeper>>>,
    next_op: AtomicU64,
}

impl std::fmt::Debug for OwnerRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OwnerRegistry")
            .field("owners", &lock(&self.owners).len())
            .finish_non_exhaustive()
    }
}

/// 1..=128 bytes of printable ASCII without spaces.
pub fn valid_owner_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_OWNER_NAME_LEN
        && name.bytes().all(|c| c > b' ' && c < 0x7f)
}

impl OwnerRegistry {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn lookup(&self, name: &str, create: bool) -> Option<Arc<Owner>> {
        if !valid_owner_name(name) {
            return None;
        }
        let mut owners = lock(&self.owners);
        if let Some(o) = owners.get(name) {
            return Some(Arc::clone(o));
        }
        if !create || owners.len() >= MAX_OWNERS {
            return None;
        }
        let owner = Arc::new(Owner {
            name: name.to_owned(),
            generation: AtomicU64::new(1),
            ops: Mutex::new(HashMap::new()),
        });
        owners.insert(name.to_owned(), Arc::clone(&owner));
        Some(owner)
    }

    /// The owner's current generation (1 or more), or 0 for an invalid name or a full table: work tagged with 0 is
    /// refused. No I/O and no lock a request holds for long, so it may run on the app's JS thread.
    pub fn generation(&self, name: &str) -> u64 {
        self.lookup(name, true).map_or(0, |o| o.generation())
    }

    /// Retires the owner's current generation and returns the new one (0 for an invalid name or a full table). From
    /// its return every check refuses older generations; [Self::sweep] stops the work that already runs.
    pub fn commit_retirement(&self, name: &str) -> u64 {
        self.lookup(name, true)
            .map_or(0, |o| o.generation.fetch_add(1, Ordering::AcqRel) + 1)
    }

    /// A fence for `generation` of `name` without an operation slot (a media route).
    pub fn fence(&self, name: &str, generation: u64) -> Result<OwnerFence, OwnerError> {
        let owner = self.lookup(name, false).ok_or(OwnerError::Retired)?;
        if generation < 1 || !owner.is_current(generation) {
            return Err(OwnerError::Retired);
        }
        Ok(OwnerFence { owner, generation })
    }

    /// Tags one operation with `generation` of `name` (read before the request's phone key was read). Refused for a
    /// generation that is not current, an unknown owner, and an owner already holding [MAX_OWNER_OPS] tags. A sweep
    /// below a newer generation cancels the tag's [OwnerTag::cancel]. The slot is released when the last clone drops.
    pub fn tag(&self, name: &str, generation: u64) -> Result<OwnerTag, OwnerError> {
        let fence = self.fence(name, generation)?;
        Self::tag_fence(&self.next_op, fence)
    }

    /// [Self::tag] for a fence already held (a media request of an owned route).
    pub fn tag_fenced(&self, fence: &OwnerFence) -> Result<OwnerTag, OwnerError> {
        Self::tag_fence(&self.next_op, fence.clone())
    }

    fn tag_fence(next_op: &AtomicU64, fence: OwnerFence) -> Result<OwnerTag, OwnerError> {
        let cancel = Cancel::new();
        let id = next_op.fetch_add(1, Ordering::Relaxed);
        {
            // The generation is read under the ops lock: a sweep that runs after this finds the tag.
            let mut ops = lock(&fence.owner.ops);
            if !fence.is_current() {
                return Err(OwnerError::Retired);
            }
            if ops.len() >= MAX_OWNER_OPS {
                return Err(OwnerError::Busy);
            }
            ops.insert(id, (fence.generation, cancel.clone()));
        }
        Ok(OwnerTag(Arc::new(TagInner { fence, id, cancel })))
    }

    /// Registers a subsystem [Self::sweep] reaches. Held weakly: a dropped subsystem is skipped.
    pub fn register_sweeper(&self, sweeper: Weak<dyn OwnerSweeper>) {
        let mut sweepers = lock(&self.sweepers);
        sweepers.retain(|s| s.strong_count() > 0);
        sweepers.push(sweeper);
    }

    /// Stops the owner's work of generations below `below`: tagged operations (their cancel fires) and whatever every
    /// registered subsystem holds for them. Work of `below` or newer, of other owners and untagged work is left alone,
    /// so a sweep that runs late never touches a newer session's requests. Returns how many it stopped.
    pub fn sweep(&self, name: &str, below: u64) -> usize {
        let Some(owner) = self.lookup(name, false) else {
            return 0;
        };
        let stop: Vec<Cancel> = lock(&owner.ops)
            .values()
            .filter(|(g, _)| *g < below)
            .map(|(_, c)| c.clone())
            .collect();
        for c in &stop {
            c.cancel();
        }
        let sweepers: Vec<_> = lock(&self.sweepers)
            .iter()
            .filter_map(Weak::upgrade)
            .collect();
        stop.len()
            + sweepers
                .iter()
                .map(|s| s.sweep_owner(&owner, below))
                .sum::<usize>()
    }
}

/// An owner generation that work was made for.
#[derive(Clone)]
pub struct OwnerFence {
    owner: Arc<Owner>,
    generation: u64,
}

impl std::fmt::Debug for OwnerFence {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OwnerFence")
            .field("generation", &self.generation)
            .field("current", &self.is_current())
            .finish()
    }
}

impl OwnerFence {
    pub fn owner(&self) -> &Arc<Owner> {
        &self.owner
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// One atomic load: false from the moment a retirement is committed.
    pub fn is_current(&self) -> bool {
        self.owner.is_current(self.generation)
    }

    /// Whether this is `owner`'s work of a generation below `below`.
    pub fn is_below(&self, owner: &Arc<Owner>, below: u64) -> bool {
        Arc::ptr_eq(&self.owner, owner) && self.generation < below
    }

    /// A key suffix that keeps different owners and generations apart.
    pub(crate) fn key_suffix(&self) -> String {
        format!("{}|{}", self.owner.name, self.generation)
    }
}

/// A tagged operation (one request). Clones share the slot; the last drop releases it.
#[derive(Clone)]
pub struct OwnerTag(Arc<TagInner>);

struct TagInner {
    fence: OwnerFence,
    id: u64,
    cancel: Cancel,
}

impl Drop for TagInner {
    fn drop(&mut self) {
        lock(&self.fence.owner.ops).remove(&self.id);
    }
}

impl std::fmt::Debug for OwnerTag {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("OwnerTag").field(&self.0.fence).finish()
    }
}

impl OwnerTag {
    pub fn fence(&self) -> &OwnerFence {
        &self.0.fence
    }

    /// Cancelled by a sweep of this tag's generation.
    pub fn cancel(&self) -> &Cancel {
        &self.0.cancel
    }

    pub fn is_current(&self) -> bool {
        self.0.fence.is_current() && !self.0.cancel.is_canceled()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn generations_only_grow_and_old_ones_are_refused() {
        let reg = OwnerRegistry::new();
        assert_eq!(reg.generation("acct"), 1);
        let tag = reg.tag("acct", 1).unwrap();
        assert!(tag.is_current());
        assert_eq!(reg.commit_retirement("acct"), 2);
        assert!(
            !tag.is_current(),
            "a commit retires the tag without a sweep"
        );
        assert_eq!(reg.tag("acct", 1).unwrap_err(), OwnerError::Retired);
        assert_eq!(reg.fence("acct", 1).unwrap_err(), OwnerError::Retired);
        assert!(reg.tag("acct", 2).is_ok());
        assert_eq!(
            reg.tag("acct", 3).unwrap_err(),
            OwnerError::Retired,
            "a future generation is refused"
        );
        assert_eq!(reg.tag("acct", 0).unwrap_err(), OwnerError::Retired);
        assert_eq!(reg.tag("never-seen", 1).unwrap_err(), OwnerError::Retired);
    }

    #[test]
    fn names_and_caps() {
        let reg = OwnerRegistry::new();
        assert_eq!(reg.generation(""), 0);
        assert_eq!(reg.generation("has space"), 0);
        assert_eq!(reg.generation(&"x".repeat(129)), 0);
        for i in 0..MAX_OWNERS {
            assert_eq!(reg.generation(&format!("o{i}")), 1);
        }
        assert_eq!(
            reg.generation("one-too-many"),
            0,
            "a full table refuses a new owner"
        );
        assert_eq!(reg.commit_retirement("one-too-many"), 0);

        let tags: Vec<_> = (0..MAX_OWNER_OPS)
            .map(|_| reg.tag("o0", 1).unwrap())
            .collect();
        assert_eq!(reg.tag("o0", 1).unwrap_err(), OwnerError::Busy);
        drop(tags);
        assert!(
            reg.tag("o0", 1).is_ok(),
            "dropping the tags frees their slots"
        );
    }

    struct CountSweeper(AtomicUsize);
    impl OwnerSweeper for CountSweeper {
        fn sweep_owner(&self, _owner: &Arc<Owner>, below: u64) -> usize {
            self.0.store(below as usize, Ordering::SeqCst);
            1
        }
    }

    #[test]
    fn sweep_cancels_only_older_generations_of_that_owner() {
        let reg = OwnerRegistry::new();
        reg.generation("a");
        reg.generation("b");
        let old = reg.tag("a", 1).unwrap();
        let other = reg.tag("b", 1).unwrap();
        let next = reg.commit_retirement("a");
        let new = reg.tag("a", next).unwrap();
        let sweeper: Arc<dyn OwnerSweeper> = Arc::new(CountSweeper(AtomicUsize::new(0)));
        reg.register_sweeper(Arc::downgrade(&sweeper));
        assert_eq!(reg.sweep("a", next), 2, "one tag and one subsystem");
        assert!(old.cancel().is_canceled());
        assert!(
            !new.cancel().is_canceled(),
            "a late sweep never touches the new generation"
        );
        assert!(!other.cancel().is_canceled(), "other owners are untouched");
        assert_eq!(reg.sweep("unknown", 5), 0);
    }
}
