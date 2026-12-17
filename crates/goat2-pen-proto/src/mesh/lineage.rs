//! Shares of ADR-0026: introductions, lineages and depths, as `pen/internal/mesh/lineage.go`.

use std::collections::HashMap;

use sha2::{Digest as _, Sha256};

use super::record::{Record, TYPE_ADMIT, TYPE_FOUND, mesh_id_of};

pub const MAX_LINEAGES: usize = 16;
pub const SHARE_ORDINARY: usize = 144;
pub const SHARE_LOCKS: usize = 16;
pub const SHARE_ADMITS: usize = 16;
pub const SHARE_REVOKES: usize = 56;
pub const FOUNDER_ADMITS: usize = 256;

/// How a key was introduced: its lineage and admission depth (the founder is 0, 0).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Intro {
    pub lineage: usize,
    pub depth: usize,
}

pub(crate) fn sort_by_hash(rs: &mut [&Record]) {
    rs.sort_by_key(|r| r.sum);
}

/// `introductions`: which keys the found and admit records of `recs` introduce, and in which lineage; with `limit`
/// the founder-admit and per-lineage admit shares apply and the kept admits are returned.
pub(crate) fn introductions<'a>(
    mesh_id: &str,
    recs: &[&'a Record],
    limit: bool,
) -> (HashMap<String, Intro>, Vec<&'a Record>) {
    let mut kept = Vec::new();
    let mut founder = String::new();
    for r in recs {
        if r.b.typ == TYPE_FOUND
            && r.b.card.as_ref().is_some_and(|c| c.c.sign_pub == r.b.by)
            && mesh_id_of(r) == mesh_id
        {
            founder.clone_from(&r.b.by);
            kept.push(*r);
            break;
        }
    }
    let mut keys: HashMap<String, Intro> = HashMap::new();
    if founder.is_empty() {
        return (keys, kept);
    }
    keys.insert(
        founder.clone(),
        Intro {
            lineage: 0,
            depth: 0,
        },
    );
    let mut fa: Vec<&Record> = Vec::new();
    let mut by_signer: HashMap<&str, Vec<&Record>> = HashMap::new();
    for r in recs {
        if r.b.typ != TYPE_ADMIT || r.b.card.is_none() {
            continue;
        }
        if r.b.by == founder {
            fa.push(r);
        } else {
            by_signer.entry(r.b.by.as_str()).or_default().push(r);
        }
    }
    fa.sort_by(|a, b| a.b.n.cmp(&b.b.n).then_with(|| a.sum.cmp(&b.sum)));
    if limit && fa.len() > FOUNDER_ADMITS {
        fa.truncate(FOUNDER_ADMITS);
    }
    kept.extend(fa.iter().copied());
    introduce(&mut keys, &fa, 1, |_, r| nonce_lineage(&card_nonce(r)));
    let mut used: HashMap<usize, usize> = HashMap::new();
    let mut depth = 2;
    loop {
        let mut level: Vec<&Record> = Vec::new();
        for (signer, rs) in &by_signer {
            if keys.get(*signer).is_some_and(|k| k.depth == depth - 1) {
                level.extend(rs.iter().copied());
            }
        }
        if level.is_empty() {
            break;
        }
        sort_by_hash(&mut level);
        let mut chosen = Vec::new();
        for r in level {
            let l = keys[r.b.by.as_str()].lineage;
            let u = used.entry(l).or_insert(0);
            if limit && *u >= SHARE_ADMITS {
                continue;
            }
            *u += 1;
            chosen.push(r);
        }
        kept.extend(chosen.iter().copied());
        introduce(&mut keys, &chosen, depth, |keys, r| {
            keys[r.b.by.as_str()].lineage
        });
        depth += 1;
    }
    (keys, kept)
}

fn card_nonce(r: &Record) -> String {
    r.b.card
        .as_ref()
        .map(|c| c.c.nonce.clone())
        .unwrap_or_default()
}

fn introduce(
    keys: &mut HashMap<String, Intro>,
    admits: &[&Record],
    depth: usize,
    lineage_of: impl Fn(&HashMap<String, Intro>, &Record) -> usize,
) {
    let mut by_hash = admits.to_vec();
    sort_by_hash(&mut by_hash);
    for r in by_hash {
        let Some(card) = &r.b.card else { continue };
        if keys.contains_key(&card.c.sign_pub) {
            continue;
        }
        let lineage = lineage_of(keys, r);
        keys.insert(card.c.sign_pub.clone(), Intro { lineage, depth });
    }
}

/// `nonceLineage`: the lineage a founder's admit with this invite nonce starts.
pub fn nonce_lineage(nonce: &str) -> usize {
    let sum = Sha256::digest(nonce.as_bytes());
    1 + usize::from(u16::from_be_bytes([sum[0], sum[1]])) % (MAX_LINEAGES - 1)
}

/// `Lineages`: the lineage each record of `recs` whose signer is introduced in `mesh_id` is charged to, by hash.
pub fn lineages(mesh_id: &str, recs: &[&Record]) -> HashMap<String, usize> {
    let (keys, _) = introductions(mesh_id, recs, false);
    let mut out = HashMap::new();
    for r in recs {
        if let Some(k) = keys.get(&r.b.by) {
            out.insert(r.hash.clone(), k.lineage);
        }
    }
    out
}
