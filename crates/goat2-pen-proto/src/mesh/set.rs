//! A node's record set for one mesh: Go's in-memory `mesh.Store` (`pen/internal/mesh/store.go`, `shares.go`)
//! without the file, which `goat2-pen-store`'s `mesh_file` adds. Merge verifies and stores records (contract
//! "Records"): unverifiable or foreign records are dropped, a record whose prev is all present is stored only if its
//! signer was introduced in its past, one whose prev is incomplete waits in the bounded pool; a mesh of the shared epoch
//! keeps the ADR-0026 shares instead.

use std::collections::{HashMap, HashSet, VecDeque};

use super::lineage::sort_by_hash;
use super::owner::{self, Owner};
use super::record::{
    self, EPOCH_SHARED, MAX_ACCOUNT_ADMIT_PREV, MAX_PREV, MAX_SHARED_PREV, MeshError, Record,
    RecordFields, TYPE_ADMIT, TYPE_FOUND, TYPE_OWNER, TYPE_REVOKE, mesh_id_of,
};
use super::shares::{bare_of, select_shares};
use super::view::{View, canonical_order_bare, compute_with};
use crate::identity::PenIdentity;
use crate::wire::ChannelTag;

/// A mesh's record set cap.
pub const MAX_RECORDS: usize = 4096;
/// Where records other than revokes stop.
pub const MAX_ORDINARY: usize = 3840;
/// Records waiting for their prev, and one signer's share of them.
pub const MAX_POOL: usize = 256;
pub const MAX_POOL_PER_SIGNER: usize = 16;

/// `ErrFull`.
pub const ERR_FULL: &str = "mesh: record set is full (3840 records, 4096 with revokes)";
/// `ErrNotMember`.
pub const ERR_NOT_MEMBER: &str = "mesh: this machine is not a member of the mesh";

#[derive(Debug, Clone)]
struct Pooled {
    r: Record,
    seq: u64,
}

/// What a merge stored, and whether a record was refused for the cap (Go's `ErrFull` beside the added records).
#[derive(Debug, Default)]
pub struct Merged {
    pub added: Vec<Record>,
    pub full: bool,
}

/// One mesh's records (Go's `Store` state under its `mu`).
#[derive(Debug, Clone)]
pub struct RecordSet {
    pub mesh_id: String,
    pub channel: ChannelTag,
    recs: HashMap<String, Record>,
    pub self_n: u64,
    /// The hash of this node's record `self_n`, which a share may have dropped.
    pub self_last: String,
    view: Option<View>,
    /// This node's signPub; its own records never wait in the pool.
    pub self_key: String,
    /// Set while reloading the node's own saved set: caps apply to records from peers.
    pub uncapped: bool,
    pub shares: bool,
    bare: HashSet<String>,
    /// The body version of this mesh's records (0 until its found record is held).
    pub version: i64,
    pool: HashMap<String, Pooled>,
    pool_seq: u64,
    pool_by: HashMap<String, usize>,
    reach: HashMap<String, HashSet<String>>,
    /// Edits of the set (Go's `changes`).
    pub changes: u64,
}

impl RecordSet {
    /// `NewStore`: an empty set for `mesh_id`.
    pub fn new(channel: ChannelTag, mesh_id: &str) -> Self {
        RecordSet {
            mesh_id: mesh_id.to_owned(),
            channel,
            recs: HashMap::new(),
            self_n: 0,
            self_last: String::new(),
            view: None,
            self_key: String::new(),
            uncapped: false,
            shares: false,
            bare: HashSet::new(),
            version: 0,
            pool: HashMap::new(),
            pool_seq: 0,
            pool_by: HashMap::new(),
            reach: HashMap::new(),
            changes: 0,
        }
    }

    /// `belongsTo`: a record of this mesh and (once known) of its version.
    pub fn belongs_to(&self, r: &Record, version: i64) -> bool {
        if version != 0 && r.b.v != version {
            return false;
        }
        if r.b.typ == TYPE_FOUND {
            return mesh_id_of(r) == self.mesh_id;
        }
        r.b.mesh == self.mesh_id
    }

    fn belongs(&self, r: &Record) -> bool {
        self.belongs_to(r, self.version)
    }

    fn verified(&self, r: &Record) -> Option<Record> {
        let mut r = r.clone();
        r.verify(self.channel).ok()?;
        Some(r)
    }

    /// `learnVersion`: verifies the batch in place up to the mesh's found record (Go's `Verify` fills the record it is
    /// called on, so those records carry their hash into the merge), then takes the mesh's version from it.
    fn learn_version(&mut self, recs: &mut [Record]) {
        for r in recs.iter_mut() {
            if r.verify(self.channel).is_err() {
                continue;
            }
            if r.b.typ == TYPE_FOUND && mesh_id_of(r) == self.mesh_id {
                self.version = r.b.v;
                self.shares = self.shares || r.b.v == EPOCH_SHARED;
                let stale: Vec<String> = self
                    .pool
                    .values()
                    .filter(|e| !self.belongs(&e.r))
                    .map(|e| e.r.hash.clone())
                    .collect();
                for h in stale {
                    self.pool_remove(&h);
                }
                return;
            }
        }
    }

    /// `Merge`: verifies and stores `recs`; returns what was stored, and whether a record was refused for the cap.
    pub fn merge(&mut self, recs: &[Record]) -> Merged {
        let out = self.merge_inner(recs);
        if !out.added.is_empty() {
            self.view = None;
            self.changes += 1;
        }
        out
    }

    /// `merge` without the change count (Go's lower-case merge, used by loads and appends). A record with an empty
    /// `hash` has not been verified yet, as a freshly decoded Go `*Record`; one with its hash set was (Go checks some
    /// duplicates on that hash before verifying).
    pub fn merge_inner(&mut self, recs: &[Record]) -> Merged {
        let mut work: Vec<Record> = recs.to_vec();
        if self.version == 0 {
            self.learn_version(&mut work);
        }
        if self.shares {
            return Merged {
                added: self.merge_shared(work),
                full: false,
            };
        }
        let mut out = Merged::default();
        for r in &work {
            let Some(r) = self.verified(r) else { continue };
            if !self.belongs(&r)
                || self.recs.contains_key(&r.hash)
                || self.pool.contains_key(&r.hash)
            {
                continue;
            }
            if self.prev_present(&r) {
                self.store_one(r, &mut out);
            } else if r.b.by != self.self_key {
                self.pool_add(r);
            }
        }
        let mut progress = !out.added.is_empty();
        while progress {
            progress = false;
            let mut ready: Vec<Pooled> = self
                .pool
                .values()
                .filter(|e| self.prev_present(&e.r))
                .cloned()
                .collect();
            ready.sort_by_key(|e| e.seq);
            for e in ready {
                self.pool_remove(&e.r.hash);
                let before = out.added.len();
                self.store_one(e.r, &mut out);
                progress = progress || out.added.len() > before;
            }
        }
        out
    }

    fn store_one(&mut self, r: Record, out: &mut Merged) {
        match self.store(&r) {
            Err(()) => out.full = true,
            Ok(true) => out.added.push(r),
            Ok(false) => {}
        }
    }

    fn prev_present(&self, r: &Record) -> bool {
        r.b.prev().iter().all(|p| self.recs.contains_key(p))
    }

    /// `store`: keeps a record whose prev is present, if its signer was introduced in its past and the caps allow it.
    fn store(&mut self, r: &Record) -> Result<bool, ()> {
        let revoke = r.b.typ == TYPE_REVOKE && !r.opaque;
        if !self.uncapped
            && (self.recs.len() >= MAX_RECORDS || (!revoke && self.recs.len() >= MAX_ORDINARY))
        {
            return Err(());
        }
        if !self.introduced(r) {
            return Ok(false);
        }
        if revoke
            && !r
                .b
                .subjects()
                .iter()
                .all(|k| self.introduced_in(k, r.b.prev()))
        {
            return Ok(false);
        }
        self.recs.insert(r.hash.clone(), r.clone());
        self.mark(&r.b.by, &r.hash);
        if (r.b.typ == TYPE_FOUND || r.b.typ == TYPE_ADMIT)
            && let Some(c) = &r.b.card
        {
            let k = c.c.sign_pub.clone();
            self.mark(&k, &r.hash);
        }
        Ok(true)
    }

    fn mark(&mut self, key: &str, hash: &str) {
        self.reach
            .entry(key.to_owned())
            .or_default()
            .insert(hash.to_owned());
    }

    fn introduced(&self, r: &Record) -> bool {
        if r.b.typ == TYPE_FOUND {
            return r.b.card.as_ref().is_some_and(|c| c.c.sign_pub == r.b.by);
        }
        self.introduced_in(&r.b.by, r.b.prev())
    }

    fn introduced_in(&self, key: &str, prev: &[String]) -> bool {
        let Some(reach) = self.reach.get(key) else {
            return false;
        };
        let mut queue: VecDeque<&str> = prev.iter().map(String::as_str).collect();
        let mut seen: HashSet<&str> = HashSet::new();
        while let Some(h) = queue.pop_front() {
            if !seen.insert(h) {
                continue;
            }
            if reach.contains(h) {
                return true;
            }
            if let Some(p) = self.recs.get(h) {
                queue.extend(p.b.prev().iter().map(String::as_str));
            }
        }
        false
    }

    fn pool_add(&mut self, r: Record) {
        if self.pool_by.get(&r.b.by).copied().unwrap_or(0) >= MAX_POOL_PER_SIGNER
            && let Some(h) = self.oldest(Some(&r.b.by))
        {
            self.pool_remove(&h);
        }
        if self.pool.len() >= MAX_POOL
            && let Some(h) = self.oldest(None)
        {
            self.pool_remove(&h);
        }
        self.pool_seq += 1;
        *self.pool_by.entry(r.b.by.clone()).or_insert(0) += 1;
        self.pool.insert(
            r.hash.clone(),
            Pooled {
                r,
                seq: self.pool_seq,
            },
        );
    }

    fn oldest(&self, by: Option<&str>) -> Option<String> {
        self.pool
            .values()
            .filter(|e| by.is_none_or(|b| e.r.b.by == b))
            .min_by_key(|e| e.seq)
            .map(|e| e.r.hash.clone())
    }

    fn pool_remove(&mut self, hash: &str) {
        let Some(e) = self.pool.remove(hash) else {
            return;
        };
        if let Some(n) = self.pool_by.get_mut(&e.r.b.by) {
            *n -= 1;
            if *n == 0 {
                self.pool_by.remove(&e.r.b.by);
            }
        }
    }

    /// Records waiting in the pool (in memory only; never saved).
    pub fn pool_len(&self) -> usize {
        self.pool.len()
    }

    /// `mergeShared`: stores `recs` under shares; the kept set is recomputed over the old and new records.
    fn merge_shared(&mut self, recs: Vec<Record>) -> Vec<Record> {
        let mut fresh: Vec<Record> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for mut r in recs {
            // Go checks the hash the record carries before verifying it (`pen/internal/mesh/shares.go` mergeShared):
            // a freshly decoded copy of a stored record has none yet, so it becomes a candidate again and takes a share
            // place twice. Kept as Go does it (D4); see the lane devlog's open gaps.
            if self.recs.contains_key(&r.hash) || seen.contains(&r.hash) {
                continue;
            }
            if r.verify(self.channel).is_err()
                || !self.belongs(&r)
                || self.pool.contains_key(&r.hash)
            {
                continue;
            }
            seen.insert(r.hash.clone());
            fresh.push(r);
        }
        if fresh.is_empty() {
            return Vec::new();
        }
        let all: Vec<Record> = self
            .recs
            .values()
            .cloned()
            .chain(self.pool.values().map(|e| e.r.clone()))
            .chain(fresh)
            .collect();
        let mut cands: Vec<&Record> = all.iter().collect();
        let (kept, keys) = select_shares(&self.mesh_id, &cands);
        let kept_hashes: HashSet<String> = kept.keys().cloned().collect();
        sort_by_hash(&mut cands);
        for r in &cands {
            if kept_hashes.contains(&r.hash) || keys.contains_key(&r.b.by) {
                self.pool_remove(&r.hash);
            } else if !self.pool.contains_key(&r.hash) && r.b.by != self.self_key {
                self.pool_add((*r).clone());
            }
        }
        let new_recs: HashMap<String, Record> = kept
            .iter()
            .map(|(h, r)| (h.clone(), (*r).clone()))
            .collect();
        let mut added: Vec<Record> = new_recs
            .values()
            .filter(|r| !self.recs.contains_key(&r.hash))
            .cloned()
            .collect();
        let new_bare = bare_of(&kept);
        drop(cands);
        self.recs = new_recs;
        self.bare = new_bare;
        added.sort_by(|a, b| a.hash.cmp(&b.hash));
        added
    }

    /// Every stored record, in no order.
    pub fn all(&self) -> Vec<&Record> {
        self.recs.values().collect()
    }

    /// `Records`: the stored set in canonical order.
    pub fn records(&self) -> Vec<Record> {
        canonical_order_bare(&self.all(), &self.bare)
            .into_iter()
            .cloned()
            .collect()
    }

    /// `Bare`: the hashes kept without a record, sorted.
    pub fn bare(&self) -> Vec<String> {
        let mut out: Vec<String> = self.bare.iter().cloned().collect();
        out.sort();
        out
    }

    /// The bare hash set.
    pub fn bare_set(&self) -> &HashSet<String> {
        &self.bare
    }

    /// `Has`.
    pub fn has(&self, hash: &str) -> bool {
        self.recs.contains_key(hash)
    }

    /// A stored record by hash.
    pub fn get(&self, hash: &str) -> Option<&Record> {
        self.recs.get(hash)
    }

    /// `Len`.
    pub fn len(&self) -> usize {
        self.recs.len()
    }

    /// Whether the set holds no record.
    pub fn is_empty(&self) -> bool {
        self.recs.is_empty()
    }

    /// `View`: the replayed view (cached until the next change).
    pub fn view(&mut self) -> &View {
        if self.view.is_none() {
            let v = compute_with(&self.mesh_id, &self.all(), &self.bare, self.shares);
            self.view = Some(v);
        }
        self.view.get_or_insert_with(View::default)
    }

    /// The view without caching it (for a shared reference).
    pub fn compute_view(&self) -> View {
        compute_with(&self.mesh_id, &self.all(), &self.bare, self.shares)
    }

    /// Drops the cached view (after a direct change).
    pub fn invalidate(&mut self) {
        self.view = None;
    }

    /// `hashes`: every stored hash, in no order.
    pub fn hashes(&self) -> Vec<String> {
        self.recs.keys().cloned().collect()
    }

    /// `missingFrom`: stored records not in `have`, in canonical order.
    pub fn missing_from(&self, have: &[String]) -> Vec<Record> {
        let known: HashSet<&str> = have.iter().map(String::as_str).collect();
        self.records()
            .into_iter()
            .filter(|r| !known.contains(r.hash.as_str()))
            .collect()
    }

    /// `heads`: the tips (records no stored record names in prev), by hash.
    pub fn heads(&self) -> Vec<String> {
        let referenced: HashSet<&str> = self
            .recs
            .values()
            .flat_map(|r| r.b.prev().iter().map(String::as_str))
            .collect();
        let mut out: Vec<String> = self
            .recs
            .keys()
            .filter(|h| !referenced.contains(h.as_str()))
            .cloned()
            .collect();
        out.sort();
        out
    }

    /// `choosePrev`: up to `limit` heads, keeping one whose past holds the signer's latest record. Go walks children in
    /// map order; this walks them by hash, which is one of the orders Go may take.
    pub fn choose_prev(&self, own: &str, limit: usize) -> Vec<String> {
        let mut heads = self.heads();
        if heads.len() <= limit || own.is_empty() {
            heads.truncate(limit);
            return heads;
        }
        let mut children: HashMap<&str, Vec<&str>> = HashMap::new();
        for r in self.recs.values() {
            for p in r.b.prev() {
                children
                    .entry(p.as_str())
                    .or_default()
                    .push(r.hash.as_str());
            }
        }
        for c in children.values_mut() {
            c.sort_unstable();
        }
        let is_head: HashSet<&str> = heads.iter().map(String::as_str).collect();
        let mut keep = String::new();
        let mut queue: VecDeque<&str> = VecDeque::from([own]);
        let mut seen: HashSet<&str> = HashSet::from([own]);
        while let Some(x) = queue.pop_front() {
            if is_head.contains(x) {
                keep = x.to_owned();
                break;
            }
            for c in children.get(x).map(Vec::as_slice).unwrap_or(&[]) {
                if seen.insert(c) {
                    queue.push_back(c);
                }
            }
        }
        let mut out = vec![keep.clone()];
        for h in heads {
            if h != keep && out.len() < limit {
                out.push(h);
            }
        }
        out.sort();
        out
    }

    /// Whether `id` is a member of the current view (Go's `memberLocked`, before retirement).
    pub fn is_member(&mut self, id: &PenIdentity) -> bool {
        let k = id.sign_pub_b64();
        self.view().members.contains_key(&k)
    }

    /// `appendLocked`: signs the signer's next record over the current heads and stores it. The caller saves.
    pub fn append(
        &mut self,
        id: &PenIdentity,
        typ: &str,
        at: i64,
        f: &RecordFields,
    ) -> Result<Record, MeshError> {
        if typ == TYPE_OWNER && (!self.shares || self.version < EPOCH_SHARED) {
            return record::fail(owner::ERR_OWNER_REQUIRES_V2);
        }
        let mut limit = MAX_PREV;
        if !f.via.is_empty() {
            limit = MAX_ACCOUNT_ADMIT_PREV;
        }
        if self.shares {
            limit = limit.min(MAX_SHARED_PREV);
        }
        let by = id.sign_pub_b64();
        let mut own = String::new();
        let mut own_n = 0u64;
        for r in self.recs.values() {
            if r.b.by == by && r.b.n >= own_n {
                if r.b.n > own_n || r.hash < own {
                    own.clone_from(&r.hash);
                }
                own_n = r.b.n;
            }
        }
        // Go's counter wraps to 0 here and SignV refuses n 0; refuse the same way.
        let Some(n) = self.self_n.max(own_n).checked_add(1) else {
            return record::fail("mesh: body v or n");
        };
        let mut prev = self.choose_prev(&own, limit);
        if self.shares && by == self.self_key && self.self_n > own_n && !self.self_last.is_empty() {
            own.clone_from(&self.self_last);
        }
        if self.shares && !own.is_empty() && !prev.contains(&own) {
            let mut p = vec![own.clone()];
            p.extend(prev.iter().take(limit.saturating_sub(1)).cloned());
            prev = p;
        }
        if self.shares {
            let adm = self.view().admission.get(&by).cloned();
            if let Some(h) = adm
                && !prev.contains(&h)
            {
                prev.push(h);
                prev.sort();
            }
        }
        let r = record::sign_v(
            self.version.max(1),
            id,
            self.channel,
            &self.mesh_id,
            typ,
            n,
            Some(&prev),
            at,
            f,
        )?;
        let merged = self.merge_inner(std::slice::from_ref(&r));
        if merged.added.len() != 1 {
            return record::fail(if merged.full {
                ERR_FULL
            } else {
                "mesh: own record was not stored"
            });
        }
        self.self_n = n;
        if by == self.self_key {
            self.self_last.clone_from(&r.hash);
        }
        self.view = None;
        self.changes += 1;
        Ok(r)
    }

    /// The winning owner (a shortcut for `view().owner`).
    pub fn owner(&mut self) -> Option<Owner> {
        self.view().owner.clone()
    }

    /// `admitOfLocked`: the stored admit whose card repeats `nonce` and carries `sub`'s keys.
    pub fn admit_of(&self, nonce: &str, sub: &super::bound::Subject) -> Option<&Record> {
        if nonce.is_empty() {
            return None;
        }
        let mut found: Vec<&Record> = self
            .recs
            .values()
            .filter(|r| r.b.typ == TYPE_ADMIT)
            .filter(|r| {
                r.b.card.as_ref().is_some_and(|c| {
                    crate::strictjson::parse(&c.body)
                        .ok()
                        .and_then(|v| super::record::CardBody::from_value(&v).ok())
                        .is_some_and(|cb| cb.nonce == nonce && sub.admits(&cb))
                })
            })
            .collect();
        found.sort_by(|a, b| a.hash.cmp(&b.hash));
        found.into_iter().next()
    }
}

/// `FromJoin`: a set from a joined record list, after checking a founding record names `mesh_id`.
pub fn from_join(
    channel: ChannelTag,
    mesh_id: &str,
    recs: &[Record],
) -> Result<RecordSet, MeshError> {
    let mut s = RecordSet::new(channel, mesh_id);
    if s.merge(recs).full {
        return record::fail(ERR_FULL);
    }
    if !s
        .recs
        .values()
        .any(|r| r.b.typ == TYPE_FOUND && mesh_id_of(r) == mesh_id)
    {
        return record::fail("mesh: joined set has no founding record for its mesh id");
    }
    Ok(s)
}
