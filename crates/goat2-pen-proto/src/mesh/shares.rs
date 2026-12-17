//! The kept set of ADR-0026 (`selectShares` in `pen/internal/mesh/shares.go`): a function of the mesh id and the
//! candidates alone, so nodes that exchanged their records keep the same ones whatever the arrival order.

use std::collections::{HashMap, HashSet};

use super::lineage::{
    Intro, SHARE_LOCKS, SHARE_ORDINARY, SHARE_REVOKES, introductions, sort_by_hash,
};
use super::record::{
    EPOCH_SHARED, Record, TYPE_ADMIT, TYPE_FOUND, TYPE_LOCK, TYPE_OWNER, TYPE_REVOKE,
};
use super::view::compute_with;

/// The kept records by hash, and the introductions they were chosen by.
pub type Kept<'a> = (HashMap<String, &'a Record>, HashMap<String, Intro>);

/// `selectShares`.
pub fn select_shares<'a>(mesh_id: &str, cands: &[&'a Record]) -> Kept<'a> {
    let (keys, admits) = introductions(mesh_id, cands, true);
    let mut kept: HashMap<String, &'a Record> =
        admits.iter().map(|r| (r.hash.clone(), *r)).collect();
    let mut groups: HashMap<(usize, bool), Vec<&'a Record>> = HashMap::new();
    let mut revokes: HashMap<(String, usize, bool), &'a Record> = HashMap::new();
    let mut owners: Vec<&'a Record> = Vec::new();
    for r in cands {
        if (r.b.typ == TYPE_FOUND || r.b.typ == TYPE_ADMIT) && !r.opaque {
            continue;
        }
        let Some(k) = keys.get(&r.b.by) else { continue };
        if r.b.typ == TYPE_REVOKE && !r.opaque {
            for sub in r.b.subjects() {
                let slot = (sub.clone(), k.lineage, r.b.compromised == Some(true));
                let best = revokes.entry(slot).or_insert(r);
                if r.sum < best.sum {
                    *best = r;
                }
            }
            continue;
        }
        if r.b.typ == TYPE_OWNER && !r.opaque && r.b.v >= EPOCH_SHARED {
            owners.push(r);
            continue;
        }
        groups
            .entry((k.lineage, r.b.typ == TYPE_LOCK && !r.opaque))
            .or_default()
            .push(r);
    }
    let mut by_lineage: HashMap<usize, Vec<&'a Record>> = HashMap::new();
    for ((_, lineage, _), r) in &revokes {
        let list = by_lineage.entry(*lineage).or_default();
        if !list.iter().any(|x| x.hash == r.hash) {
            list.push(r);
        }
    }
    for rs in by_lineage.values_mut() {
        sort_by_hash(rs);
        for r in rs.iter().take(SHARE_REVOKES) {
            kept.insert(r.hash.clone(), r);
        }
    }
    for ((_, lock), rs) in groups.iter_mut() {
        sort_by_hash(rs);
        if *lock {
            for r in rs.iter().take(SHARE_LOCKS) {
                kept.insert(r.hash.clone(), r);
            }
        }
    }
    let ordinary = |into: &mut HashMap<String, &'a Record>, winner_lineage: Option<usize>| {
        for ((lineage, lock), rs) in &groups {
            if *lock {
                continue;
            }
            let limit = if Some(*lineage) == winner_lineage {
                SHARE_ORDINARY - 1
            } else {
                SHARE_ORDINARY
            };
            for r in rs.iter().take(limit) {
                into.insert(r.hash.clone(), r);
            }
        }
    };
    if owners.is_empty() {
        ordinary(&mut kept, None);
        return (kept, keys);
    }
    // Singleton compaction for owner records: keep only the winning effective one, charged to its signer's ordinary share.
    let mut excluded: HashSet<String> = HashSet::new();
    loop {
        let mut eval = kept.clone();
        ordinary(&mut eval, None);
        let mut any_owner = false;
        for r in &owners {
            if !excluded.contains(&r.hash) {
                eval.insert(r.hash.clone(), r);
                any_owner = true;
            }
        }
        let winner = if any_owner {
            let recs: Vec<&Record> = eval.values().copied().collect();
            let ev = compute_with(mesh_id, &recs, &bare_of(&eval), true);
            ev.owner_record.and_then(|h| eval.get(&h).copied())
        } else {
            None
        };
        let Some(winner) = winner else {
            ordinary(&mut kept, None);
            return (kept, keys);
        };
        let winner_lineage = keys.get(&winner.b.by).map_or(0, |k| k.lineage);
        let mut trial = kept.clone();
        trial.insert(winner.hash.clone(), winner);
        ordinary(&mut trial, Some(winner_lineage));
        if owners.len() == 1
            && groups.get(&(winner_lineage, false)).map_or(0, Vec::len) < SHARE_ORDINARY
        {
            return (trial, keys);
        }
        let recs: Vec<&Record> = trial.values().copied().collect();
        let check = compute_with(mesh_id, &recs, &bare_of(&trial), true);
        if check.owner_record.as_deref() == Some(winner.hash.as_str()) {
            return (trial, keys);
        }
        excluded.insert(winner.hash.clone());
    }
}

/// `bareOf`: the hashes the kept records name in prev without holding their record.
pub fn bare_of(recs: &HashMap<String, &Record>) -> HashSet<String> {
    let mut bare = HashSet::new();
    for r in recs.values() {
        for p in r.b.prev() {
            if !recs.contains_key(p) {
                bare.insert(p.clone());
            }
        }
    }
    bare
}
