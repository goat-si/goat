//! The view replayed from a record set: canonical order, forks, signer counters, prev links, revokes (plain and
//! compromised), account binding, lock mode and owner, exactly as `pen/internal/mesh/view.go`.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BinaryHeap, HashMap, HashSet};

use super::owner::{self, Owner};
use super::record::{
    Account, EPOCH_SHARED, Record, TYPE_ACCOUNT, TYPE_ADDRS, TYPE_ADMIT, TYPE_FOUND,
    TYPE_HOST_KEYS, TYPE_LOCK, TYPE_NAME, TYPE_OWNER, TYPE_REVOKE, account_of, email_of,
    mesh_id_of, node_id_of,
};
use crate::strictjson::{self, Value};

/// A node in the view (Go's `Member`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Member {
    pub node_id: String,
    pub sign_pub: String,
    pub noise_pub: String,
    pub name: String,
    pub admitted_by: String,
    /// Go's nil slice is `None` (and an empty list from a record is nil there too).
    pub host_keys: Option<Vec<String>>,
    pub user: String,
    pub addrs: Option<Vec<String>>,
    pub addrs_n: u64,
    pub since: i64,
    pub via: String,
    pub email: String,
}

impl Member {
    /// `Member`'s JSON in Go's field order, `omitempty` members left out.
    pub fn to_value(&self) -> Value {
        let mut m = vec![
            ("nodeId".into(), Value::str(&self.node_id)),
            ("signPub".into(), Value::str(&self.sign_pub)),
            ("noisePub".into(), Value::str(&self.noise_pub)),
            ("name".into(), Value::str(&self.name)),
        ];
        if !self.admitted_by.is_empty() {
            m.push(("admittedBy".into(), Value::str(&self.admitted_by)));
        }
        if let Some(k) = self.host_keys.as_deref().filter(|k| !k.is_empty()) {
            m.push(("hostKeys".into(), Value::strings(Some(k))));
        }
        if !self.user.is_empty() {
            m.push(("user".into(), Value::str(&self.user)));
        }
        if let Some(a) = self.addrs.as_deref().filter(|a| !a.is_empty()) {
            m.push(("addrs".into(), Value::strings(Some(a))));
        }
        if self.addrs_n != 0 {
            m.push(("addrsN".into(), Value::int(self.addrs_n)));
        }
        m.push(("since".into(), Value::int(self.since)));
        if !self.via.is_empty() {
            m.push(("via".into(), Value::str(&self.via)));
        }
        if !self.email.is_empty() {
            m.push(("email".into(), Value::str(&self.email)));
        }
        Value::Object(m)
    }
}

/// The state replayed from a record set (Go's `View`). Maps are keyed by signPub.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct View {
    pub mesh_id: String,
    pub members: BTreeMap<String, Member>,
    /// Revoked keys; a key that was once a member keeps its last member entry.
    pub revoked: BTreeMap<String, Member>,
    /// The canonical replay order (record hashes).
    pub order: Vec<String>,
    /// Records that took effect.
    pub effective: HashSet<String>,
    /// The mesh's binding (`None` when unbound).
    pub account: Option<Account>,
    /// Lock mode: fail closed, so a mesh with no unlock is locked.
    pub locked: bool,
    /// An effective lock-on record is in force (false when locked only by the fail-closed default).
    pub explicit_lock: bool,
    pub owner: Option<Owner>,
    /// The winning owner record's hash.
    pub owner_record: Option<String>,
    /// By signPub, the found or admit record that made the key a member.
    pub admission: HashMap<String, String>,
}

fn sort_members(m: &BTreeMap<String, Member>) -> Vec<Member> {
    let mut out: Vec<Member> = m.values().cloned().collect();
    out.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.node_id.cmp(&b.node_id)));
    out
}

impl View {
    /// `SortedMembers`: current members by name, then nodeId.
    pub fn sorted_members(&self) -> Vec<Member> {
        sort_members(&self.members)
    }

    /// `SortedRevoked`: revoked keys by name, then nodeId.
    pub fn sorted_revoked(&self) -> Vec<Member> {
        sort_members(&self.revoked)
    }

    /// `MemberByNoise`.
    pub fn member_by_noise(&self, noise_pub_b64: &str) -> Option<&Member> {
        self.members.values().find(|m| m.noise_pub == noise_pub_b64)
    }

    /// `MemberByNodeID`.
    pub fn member_by_node_id(&self, node_id: &str) -> Option<&Member> {
        self.members.values().find(|m| m.node_id == node_id)
    }

    /// `RevokedByNodeID`.
    pub fn revoked_by_node_id(&self, node_id: &str) -> Option<&Member> {
        self.revoked.values().find(|m| m.node_id == node_id)
    }
}

struct BySum<'a>(&'a Record);

impl PartialEq for BySum<'_> {
    fn eq(&self, o: &Self) -> bool {
        self.0.sum == o.0.sum
    }
}
impl Eq for BySum<'_> {}
impl PartialOrd for BySum<'_> {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for BySum<'_> {
    /// Reversed: `BinaryHeap` pops the greatest, Go's heap the smallest raw SHA-256.
    fn cmp(&self, o: &Self) -> Ordering {
        o.0.sum.cmp(&self.0.sum)
    }
}

/// `CanonicalOrder`: Kahn's topological order over prev edges, smallest raw SHA-256 first among ready records.
/// Records whose prev is not all in the set are left out.
pub fn canonical_order<'a>(recs: &[&'a Record]) -> Vec<&'a Record> {
    canonical_order_bare(recs, &HashSet::new())
}

/// `canonicalOrder`: as [`canonical_order`], where a prev in `bare` counts as present (ADR-0026 bare hashes).
pub fn canonical_order_bare<'a>(recs: &[&'a Record], bare: &HashSet<String>) -> Vec<&'a Record> {
    let mut by_hash: HashMap<&str, &'a Record> = HashMap::with_capacity(recs.len());
    for r in recs {
        by_hash.insert(r.hash.as_str(), r);
    }
    let mut indeg: HashMap<&str, i64> = HashMap::with_capacity(by_hash.len());
    let mut children: HashMap<&str, Vec<&'a Record>> = HashMap::new();
    let mut ready = BinaryHeap::new();
    for r in by_hash.values() {
        let mut missing = false;
        let mut held = 0;
        for p in r.b.prev() {
            if !by_hash.contains_key(p.as_str()) {
                missing = missing || !bare.contains(p);
                continue;
            }
            held += 1;
            children.entry(p.as_str()).or_default().push(r);
        }
        if missing {
            indeg.insert(r.hash.as_str(), -1);
        } else if held == 0 {
            ready.push(BySum(r));
        } else {
            indeg.insert(r.hash.as_str(), held);
        }
    }
    let mut out = Vec::with_capacity(by_hash.len());
    while let Some(BySum(r)) = ready.pop() {
        out.push(r);
        if let Some(cs) = children.get(r.hash.as_str()) {
            for c in cs {
                let d = indeg.entry(c.hash.as_str()).or_insert(0);
                *d -= 1;
                if *d == 0 {
                    ready.push(BySum(c));
                }
            }
        }
    }
    out
}

/// `Compute`: replays `recs` in canonical order.
pub fn compute(mesh_id: &str, recs: &[&Record]) -> View {
    compute_with(mesh_id, recs, &HashSet::new(), false)
}

/// `compute`: as [`compute`], where a prev in `bare` counts as present and holds nothing, and with `direct` a record's
/// own previous one counts only when named in its prev (ADR-0026).
pub fn compute_with(mesh_id: &str, recs: &[&Record], bare: &HashSet<String>, direct: bool) -> View {
    let order = canonical_order_bare(recs, bare);
    let mut v = View {
        mesh_id: mesh_id.to_owned(),
        ..View::default()
    };
    let mut pos: HashMap<&str, usize> = HashMap::with_capacity(order.len());
    for (i, r) in order.iter().enumerate() {
        pos.insert(r.hash.as_str(), i);
        v.order.push(r.hash.clone());
    }
    let words = order.len().div_ceil(64);
    let mut anc: Vec<Vec<u64>> = Vec::with_capacity(order.len());
    let mut by_chain: HashMap<(&str, u64), Vec<usize>> = HashMap::new();
    for (i, r) in order.iter().enumerate() {
        let mut a = vec![0u64; words];
        for p in r.b.prev() {
            let Some(&j) = pos.get(p.as_str()) else {
                continue;
            };
            for (w, x) in anc[j].iter().enumerate() {
                a[w] |= x;
            }
            a[j / 64] |= 1 << (j % 64);
        }
        anc.push(a);
        by_chain
            .entry((r.b.by.as_str(), r.b.n))
            .or_default()
            .push(i);
    }
    let has = |a: &Vec<u64>, j: usize| a[j / 64] & (1 << (j % 64)) != 0;
    let mut claimed: HashSet<(&str, u64)> = HashSet::new();
    let mut used_nonces: HashSet<String> = HashSet::new();
    let mut admitted: HashMap<String, Vec<String>> = HashMap::new();
    let mut compromised: HashSet<String> = HashSet::new();
    let (mut accounts, mut locks_on, mut locks_off, mut owners) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());

    fn revoke(v: &mut View, k: &str) {
        if let Some(m) = v.members.remove(k) {
            v.revoked.insert(k.to_owned(), m);
        } else if !v.revoked.contains_key(k) {
            v.revoked.insert(
                k.to_owned(),
                Member {
                    sign_pub: k.to_owned(),
                    node_id: node_id_of(k),
                    ..Member::default()
                },
            );
        }
    }

    for (i, r) in order.iter().enumerate() {
        let b = &r.b;
        let key = (b.by.as_str(), b.n);
        if !claimed.insert(key) {
            continue; // a fork: a second record with the same signer and n
        }
        if b.n > 1 {
            let mut in_past = false;
            let empty = Vec::new();
            let prev_chain = by_chain.get(&(b.by.as_str(), b.n - 1)).unwrap_or(&empty);
            for &j in prev_chain {
                if direct && !b.prev().contains(&order[j].hash) {
                    continue;
                }
                if has(&anc[i], j) {
                    in_past = true;
                    break;
                }
            }
            if !in_past && direct && prev_chain.is_empty() {
                in_past = b.prev().iter().any(|p| bare.contains(p));
            }
            if !in_past {
                continue;
            }
        }
        if r.opaque {
            continue;
        }
        if b.typ == TYPE_FOUND {
            if mesh_id_of(r) != mesh_id || !v.members.is_empty() {
                continue;
            }
            let Some(card) = &b.card else { continue };
            let c = &card.c;
            v.members.insert(
                c.sign_pub.clone(),
                Member {
                    node_id: c.node_id.clone(),
                    sign_pub: c.sign_pub.clone(),
                    noise_pub: c.noise_pub.clone(),
                    name: c.name.clone(),
                    since: b.at,
                    ..Member::default()
                },
            );
            v.admission.insert(c.sign_pub.clone(), r.hash.clone());
            used_nonces.insert(c.nonce.clone());
            v.effective.insert(r.hash.clone());
            continue;
        }
        if !v.members.contains_key(&b.by) {
            continue;
        }
        match b.typ.as_str() {
            TYPE_ADMIT => {
                let Some(card) = &b.card else { continue };
                let c = &card.c;
                if v.revoked.contains_key(&c.sign_pub) || used_nonces.contains(&c.nonce) {
                    continue;
                }
                if v.members.contains_key(&c.sign_pub) {
                    continue;
                }
                if v.members
                    .values()
                    .any(|m| m.noise_pub == c.noise_pub || m.node_id == c.node_id)
                {
                    continue;
                }
                used_nonces.insert(c.nonce.clone());
                let mut m = Member {
                    node_id: c.node_id.clone(),
                    sign_pub: c.sign_pub.clone(),
                    noise_pub: c.noise_pub.clone(),
                    name: c.name.clone(),
                    admitted_by: b.by.clone(),
                    since: b.at,
                    ..Member::default()
                };
                if let Some(via) = &b.via {
                    m.via.clone_from(via);
                    m.email = email_of(b.email.as_deref().unwrap_or_default()).to_owned();
                }
                v.members.insert(c.sign_pub.clone(), m);
                v.admission.insert(c.sign_pub.clone(), r.hash.clone());
                admitted
                    .entry(b.by.clone())
                    .or_default()
                    .push(c.sign_pub.clone());
            }
            TYPE_REVOKE => {
                for s in b.subjects() {
                    if b.compromised == Some(true) {
                        let mut queue = vec![s.clone()];
                        let mut seen: HashSet<String> = HashSet::from([s.clone()]);
                        let mut qi = 0;
                        while qi < queue.len() {
                            let x = queue[qi].clone();
                            qi += 1;
                            revoke(&mut v, &x);
                            compromised.insert(x.clone());
                            for y in admitted.get(&x).map(Vec::as_slice).unwrap_or(&[]) {
                                if seen.insert(y.clone()) {
                                    queue.push(y.clone());
                                }
                            }
                        }
                    } else {
                        revoke(&mut v, s);
                    }
                }
            }
            TYPE_NAME => {
                let Some(m) = v.members.get_mut(&b.subject) else {
                    continue;
                };
                m.name.clone_from(&b.name);
            }
            TYPE_HOST_KEYS => {
                if let Some(m) = v.members.get_mut(&b.by) {
                    m.host_keys = b.keys.clone().filter(|k| !k.is_empty());
                    m.user = b.user.clone().unwrap_or_default();
                }
            }
            TYPE_ADDRS => {
                if let Some(m) = v.members.get_mut(&b.by)
                    && b.n > m.addrs_n
                {
                    m.addrs = b.addrs.clone().filter(|a| !a.is_empty());
                    m.addrs_n = b.n;
                }
            }
            TYPE_ACCOUNT => accounts.push(i),
            TYPE_LOCK => {
                if b.on == Some(true) {
                    locks_on.push(i);
                } else {
                    locks_off.push(i);
                }
            }
            TYPE_OWNER => {
                if b.v < EPOCH_SHARED {
                    continue;
                }
                owners.push(i);
            }
            _ => {}
        }
        v.effective.insert(r.hash.clone());
    }
    let kept = |idx: &[usize]| -> Vec<usize> {
        idx.iter()
            .copied()
            .filter(|&i| !compromised.contains(&order[i].b.by))
            .collect()
    };
    if let Some(&last) = kept(&accounts).last() {
        let rec = order[last];
        let keys = strictjson::keys(&rec.body).unwrap_or_default();
        v.account = account_of(&rec.b, &keys).ok().flatten();
    }
    let kept_owners = kept(&owners);
    if let Some((&first, rest)) = kept_owners.split_first() {
        let mut best = order[first];
        for &idx in rest {
            if owner::owner_better(order[idx], best) {
                best = order[idx];
            }
        }
        v.owner_record = Some(best.hash.clone());
        v.owner = owner::owner_from_record(best);
    }
    v.locked = true;
    for off in kept(&locks_off) {
        if locks_on.iter().all(|&j| has(&anc[off], j)) {
            v.locked = false;
            break;
        }
    }
    v.explicit_lock = v.locked && !locks_on.is_empty();
    v
}
