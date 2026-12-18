//! The owner lineage guard (`owner_lineage.go`): one canonical owner lineage per account subject, so no second lineage
//! or mesh is ever admitted for an account, at once or one after the other, without a transfer that raises the
//! generation. A released slot leaves a generation tombstone (at most [`DEFAULT_MAX_OWNER_LINEAGE_SLOTS`], the oldest
//! dropped first), so a stale generation never claims it back.
//!
//! Owner: lane P2-H (phones and browsers). Ports `pen/internal/daemon/owner_lineage.go`.

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, MutexGuard};

use goat2_pen_proto::mesh::view::View;

use super::revocation::{Now, unix_ns};

/// The tombstones kept (`DefaultMaxOwnerLineageSlots`).
pub const DEFAULT_MAX_OWNER_LINEAGE_SLOTS: usize = 65_536;

/// Why a lineage operation failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LineageError {
    #[error("daemon: invalid owner lineage")]
    Invalid,
    #[error("daemon: split-brain owner lineage conflict")]
    SplitBrain,
    #[error("daemon: stale owner lineage generation")]
    Stale,
    #[error("daemon: owner lineage slot not found")]
    NotFound,
}

/// A refused claim, transfer or reconcile: the slot that stands (a tombstone's generation alone for a stale claim after
/// a release) and why.
pub type Conflict = Box<(Lineage, LineageError)>;

/// The canonical owner lineage of an account (`CanonicalOwnerLineage`); times are Unix ns (None: Go's zero time).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Lineage {
    pub account_sub: String,
    pub lineage_id: String,
    pub mesh_id: String,
    pub owner_node_id: String,
    pub generation: u64,
    pub lamport: u64,
    pub updated_at: Option<i128>,
}

struct Tomb {
    max_gen: u64,
    order: u64,
}

#[derive(Default)]
struct State {
    slots: HashMap<String, Lineage>,
    tombs: HashMap<String, Tomb>,
    /// (order, account) oldest first; an entry whose order no longer matches its tomb is stale.
    tomb_order: VecDeque<(u64, String)>,
    next: u64,
}

impl State {
    fn delete_tomb(&mut self, sub: &str) {
        self.tombs.remove(sub);
    }

    fn record_tomb(&mut self, sub: &str, generation: u64, cap: usize) {
        if sub.is_empty() || generation == 0 {
            return;
        }
        self.next += 1;
        let order = self.next;
        if let Some(t) = self.tombs.get_mut(sub) {
            t.max_gen = t.max_gen.max(generation);
            t.order = order;
            self.tomb_order.push_back((order, sub.to_owned()));
            self.compact();
            return;
        }
        while self.tombs.len() >= cap {
            let Some((o, s)) = self.tomb_order.pop_front() else {
                break;
            };
            if self.tombs.get(&s).is_some_and(|t| t.order == o) {
                self.tombs.remove(&s);
            }
        }
        self.tombs.insert(
            sub.to_owned(),
            Tomb {
                max_gen: generation,
                order,
            },
        );
        self.tomb_order.push_back((order, sub.to_owned()));
        self.compact();
    }

    /// Drops the order entries a later touch or a removal made stale, so the queue stays within twice the tombstones.
    fn compact(&mut self) {
        if self.tomb_order.len() > 2 * self.tombs.len() + 16 {
            let tombs = &self.tombs;
            self.tomb_order
                .retain(|(o, s)| tombs.get(s).is_some_and(|t| t.order == *o));
        }
    }
}

/// The guard (`OwnerLineageGuard`).
pub struct OwnerLineageGuard {
    now: Now,
    max_tombs: usize,
    st: Mutex<State>,
}

impl std::fmt::Debug for OwnerLineageGuard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OwnerLineageGuard").finish_non_exhaustive()
    }
}

fn normalize(mut c: Lineage, now: i128) -> Result<Lineage, LineageError> {
    c.account_sub = c.account_sub.trim().to_owned();
    c.lineage_id = c.lineage_id.trim().to_owned();
    c.mesh_id = c.mesh_id.trim().to_owned();
    c.owner_node_id = c.owner_node_id.trim().to_owned();
    if c.lineage_id.is_empty() && !c.mesh_id.is_empty() {
        c.lineage_id = c.mesh_id.clone();
    }
    if c.account_sub.is_empty() || c.lineage_id.is_empty() || c.generation == 0 {
        return Err(LineageError::Invalid);
    }
    c.updated_at = Some(c.updated_at.unwrap_or(now));
    Ok(c)
}

impl OwnerLineageGuard {
    /// `NewOwnerLineageGuard`.
    pub fn new(now: Now) -> Self {
        Self::with_cap(now, DEFAULT_MAX_OWNER_LINEAGE_SLOTS)
    }

    /// A guard keeping at most `max_tombs` tombstones.
    pub fn with_cap(now: Now, max_tombs: usize) -> Self {
        OwnerLineageGuard {
            now,
            max_tombs: if max_tombs == 0 {
                DEFAULT_MAX_OWNER_LINEAGE_SLOTS
            } else {
                max_tombs
            },
            st: Mutex::new(State::default()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.st.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn now(&self) -> i128 {
        unix_ns((self.now)())
    }

    /// `ClaimOwnerLineage`: claims or refreshes the slot of `claim.account_sub`; a competing lineage or mesh fails
    /// closed. On a conflict the current slot comes back with the error.
    pub fn claim(&self, claim: Lineage) -> Result<Lineage, Conflict> {
        let mut next =
            normalize(claim, self.now()).map_err(|e| Box::new((Lineage::default(), e)))?;
        let mut st = self.lock();
        if let Some(cur) = st.slots.get(&next.account_sub).cloned() {
            if cur.lineage_id != next.lineage_id
                || (!cur.mesh_id.is_empty()
                    && !next.mesh_id.is_empty()
                    && cur.mesh_id != next.mesh_id)
            {
                return Err(Box::new((cur, LineageError::SplitBrain)));
            }
            if next.generation < cur.generation
                || (next.generation == cur.generation && next.lamport < cur.lamport)
            {
                return Err(Box::new((cur, LineageError::Stale)));
            }
            if next.mesh_id.is_empty() {
                next.mesh_id = cur.mesh_id.clone();
            }
            if next.owner_node_id.is_empty() {
                next.owner_node_id = cur.owner_node_id.clone();
            }
            next.lamport = next.lamport.max(cur.lamport);
            st.slots.insert(next.account_sub.clone(), next.clone());
            return Ok(next);
        }
        if let Some(t) = st.tombs.get(&next.account_sub)
            && next.generation <= t.max_gen
        {
            let cur = Lineage {
                account_sub: next.account_sub.clone(),
                generation: t.max_gen,
                ..Lineage::default()
            };
            return Err(Box::new((cur, LineageError::Stale)));
        }
        st.slots.insert(next.account_sub.clone(), next.clone());
        st.delete_tomb(&next.account_sub);
        Ok(next)
    }

    /// `VerifyOwnerLineage`.
    pub fn verify(&self, account_sub: &str, lineage_id: &str) -> Result<(), LineageError> {
        let (sub, lin) = (account_sub.trim(), lineage_id.trim());
        if sub.is_empty() || lin.is_empty() {
            return Err(LineageError::Invalid);
        }
        match self.lock().slots.get(sub) {
            None => Err(LineageError::NotFound),
            Some(c) if c.lineage_id != lin => Err(LineageError::SplitBrain),
            Some(_) => Ok(()),
        }
    }

    /// `verifyIfPresent`: checks only once a slot was claimed.
    pub fn verify_if_present(
        &self,
        account_sub: &str,
        lineage_id: &str,
    ) -> Result<(), LineageError> {
        match self.lock().slots.get(account_sub) {
            Some(c) if c.lineage_id != lineage_id => Err(LineageError::SplitBrain),
            _ => Ok(()),
        }
    }

    /// `TransferOwnerLineage`: swaps the slot from `prev` to `next`, which must raise the generation.
    pub fn transfer(
        &self,
        account_sub: &str,
        prev: &str,
        mut next: Lineage,
    ) -> Result<Lineage, Conflict> {
        let (sub, prev) = (account_sub.trim(), prev.trim());
        let invalid = || Box::new((Lineage::default(), LineageError::Invalid));
        if sub.is_empty() || prev.is_empty() {
            return Err(invalid());
        }
        if next.account_sub.trim().is_empty() {
            next.account_sub = sub.to_owned();
        } else if next.account_sub.trim() != sub {
            return Err(invalid());
        }
        let norm = normalize(next, self.now()).map_err(|e| Box::new((Lineage::default(), e)))?;
        let mut st = self.lock();
        let Some(cur) = st.slots.get(sub).cloned() else {
            return Err(Box::new((Lineage::default(), LineageError::NotFound)));
        };
        if cur.lineage_id != prev {
            return Err(Box::new((cur, LineageError::SplitBrain)));
        }
        if norm.generation <= cur.generation {
            return Err(Box::new((cur, LineageError::Stale)));
        }
        st.slots.insert(sub.to_owned(), norm.clone());
        st.delete_tomb(sub);
        Ok(norm)
    }

    /// `ReleaseOwnerLineage`: removes the slot when `lineage_id` holds it, leaving its tombstone.
    pub fn release(&self, account_sub: &str, lineage_id: &str) -> Result<(), LineageError> {
        let (sub, lin) = (account_sub.trim(), lineage_id.trim());
        if sub.is_empty() || lin.is_empty() {
            return Err(LineageError::Invalid);
        }
        let mut st = self.lock();
        let Some(cur) = st.slots.get(sub).cloned() else {
            return Err(LineageError::NotFound);
        };
        if cur.lineage_id != lin {
            return Err(LineageError::SplitBrain);
        }
        st.record_tomb(sub, cur.generation, self.max_tombs);
        st.slots.remove(sub);
        Ok(())
    }

    /// `ForceReleaseOwnerLineage`: removes any slot of `account_sub`, keeping its tombstone; whether one was held.
    pub fn force_release(&self, account_sub: &str) -> bool {
        let sub = account_sub.trim();
        if sub.is_empty() {
            return false;
        }
        let mut st = self.lock();
        let Some(cur) = st.slots.remove(sub) else {
            return false;
        };
        st.record_tomb(sub, cur.generation, self.max_tombs);
        true
    }

    /// `Current`.
    pub fn current(&self, account_sub: &str) -> Option<Lineage> {
        let sub = account_sub.trim();
        if sub.is_empty() {
            return None;
        }
        self.lock().slots.get(sub).cloned()
    }

    /// `TombstoneMaxGen`.
    pub fn tombstone_max_gen(&self, account_sub: &str) -> Option<u64> {
        let sub = account_sub.trim();
        if sub.is_empty() {
            return None;
        }
        self.lock().tombs.get(sub).map(|t| t.max_gen)
    }

    /// `ReconcileView`: the bound account's slot follows the view's mesh and owner; another mesh already canonical for
    /// the account fails closed, and a released account's tombstone refuses generation 1. `Ok(None)` for an unbound view.
    pub fn reconcile(&self, v: &View) -> Result<Option<Lineage>, Conflict> {
        let Some(a) = v.account.as_ref() else {
            return Ok(None);
        };
        let (sub, mesh_id) = (a.sub.trim(), v.mesh_id.trim());
        if sub.is_empty() || mesh_id.is_empty() {
            return Ok(None);
        }
        let (owner_node, lamport) = v.owner.as_ref().map_or((String::new(), 0), |o| {
            (o.signer_node_id.trim().to_owned(), o.lamport)
        });
        let now = self.now();
        let mut st = self.lock();
        if let Some(mut cur) = st.slots.get(sub).cloned() {
            if cur.lineage_id != mesh_id || (!cur.mesh_id.is_empty() && cur.mesh_id != mesh_id) {
                return Err(Box::new((cur, LineageError::SplitBrain)));
            }
            if !owner_node.is_empty() {
                cur.owner_node_id = owner_node;
            }
            if cur.mesh_id.is_empty() {
                cur.mesh_id = mesh_id.to_owned();
            }
            cur.lamport = cur.lamport.max(lamport);
            cur.updated_at = Some(now);
            st.slots.insert(sub.to_owned(), cur.clone());
            return Ok(Some(cur));
        }
        if let Some(t) = st.tombs.get(sub)
            && 1 <= t.max_gen
        {
            let cur = Lineage {
                account_sub: sub.to_owned(),
                generation: t.max_gen,
                ..Lineage::default()
            };
            return Err(Box::new((cur, LineageError::Stale)));
        }
        let slot = Lineage {
            account_sub: sub.to_owned(),
            lineage_id: mesh_id.to_owned(),
            mesh_id: mesh_id.to_owned(),
            owner_node_id: owner_node,
            generation: 1,
            lamport,
            updated_at: Some(now),
        };
        st.slots.insert(sub.to_owned(), slot.clone());
        st.delete_tomb(sub);
        Ok(Some(slot))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::SystemTime;

    use super::*;

    fn guard(cap: usize) -> OwnerLineageGuard {
        OwnerLineageGuard::with_cap(Arc::new(SystemTime::now), cap)
    }

    fn claim(sub: &str, lin: &str, generation: u64) -> Lineage {
        Lineage {
            account_sub: sub.into(),
            lineage_id: lin.into(),
            generation,
            ..Lineage::default()
        }
    }

    /// `owner_lineage_test.go`: one lineage per account, monotonic generations, transfer, release and tombstones.
    #[test]
    fn one_canonical_lineage_per_account() {
        let g = guard(0);
        assert_eq!(
            g.claim(claim("s", "", 1)).unwrap_err().1,
            LineageError::Invalid
        );
        let mut by_mesh = claim("s", "", 1);
        by_mesh.mesh_id = "m1".into();
        assert_eq!(
            g.claim(by_mesh).unwrap().lineage_id,
            "m1",
            "the mesh id names the lineage"
        );
        assert_eq!(
            g.claim(claim("s", "m2", 5)).unwrap_err().1,
            LineageError::SplitBrain
        );
        assert_eq!(g.verify("s", "m1"), Ok(()));
        assert_eq!(g.verify("s", "m2"), Err(LineageError::SplitBrain));
        assert_eq!(g.verify("t", "m1"), Err(LineageError::NotFound));
        assert_eq!(
            g.transfer("s", "m1", claim("", "m2", 1)).unwrap_err().1,
            LineageError::Stale
        );
        assert_eq!(
            g.transfer("s", "m2", claim("", "m3", 2)).unwrap_err().1,
            LineageError::SplitBrain
        );
        assert_eq!(
            g.transfer("s", "m1", claim("", "m2", 2))
                .unwrap()
                .lineage_id,
            "m2"
        );
        assert_eq!(g.release("s", "m1"), Err(LineageError::SplitBrain));
        assert_eq!(g.release("s", "m2"), Ok(()));
        assert_eq!(g.tombstone_max_gen("s"), Some(2));
        assert_eq!(
            g.claim(claim("s", "m9", 2)).unwrap_err().1,
            LineageError::Stale
        );
        assert!(g.claim(claim("s", "m9", 3)).is_ok());
        assert_eq!(
            g.tombstone_max_gen("s"),
            None,
            "a fresh claim clears the tombstone"
        );
        assert!(g.force_release("s"));
        assert!(!g.force_release("s"));
    }

    /// Touching one tombstone again and again keeps the order queue bounded.
    #[test]
    fn the_order_queue_stays_bounded() {
        let g = guard(4);
        for i in 0..1000 {
            g.claim(claim("s", "m", i + 1)).unwrap();
            assert!(g.force_release("s"));
        }
        let st = g.lock();
        assert!(
            st.tomb_order.len() <= 2 * st.tombs.len() + 17,
            "{} entries",
            st.tomb_order.len()
        );
        drop(st);
        assert_eq!(g.tombstone_max_gen("s"), Some(1000));
    }

    /// The oldest tombstone goes first once the cap is reached.
    #[test]
    fn tombstones_are_bounded() {
        let g = guard(2);
        for s in ["a", "b", "c"] {
            g.claim(claim(s, "m", 4)).unwrap();
            assert!(g.force_release(s));
        }
        assert_eq!(g.tombstone_max_gen("a"), None);
        assert_eq!(g.tombstone_max_gen("b"), Some(4));
        assert_eq!(g.tombstone_max_gen("c"), Some(4));
    }

    /// An equal generation with a lower lamport is stale; the slot keeps the higher lamport.
    #[test]
    fn lamport_orders_equal_generations() {
        let g = guard(0);
        let mut c = claim("s", "m", 1);
        c.lamport = 5;
        g.claim(c.clone()).unwrap();
        c.lamport = 4;
        assert_eq!(g.claim(c.clone()).unwrap_err().1, LineageError::Stale);
        c.generation = 2;
        assert_eq!(g.claim(c).unwrap().lamport, 5);
    }
}
