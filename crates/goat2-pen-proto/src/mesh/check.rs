//! `admittedCleanly` of `pen/internal/mesh/check.go`: whether a joiner's records make it a member through keys the
//! serving member trusts.

use super::view::View;

/// Walking from `k` toward the founder through the admits in `v`: accept at the first key `own` counts as a current
/// member, refuse at the first key `own` revoked; keys `own` never heard of are walked through.
pub fn admitted_cleanly(v: &View, own: &View, k: &str) -> bool {
    let Some(mut m) = v.members.get(k) else {
        return false;
    };
    for _ in 0..(v.members.len() + v.revoked.len() + 1) {
        let key = m.sign_pub.as_str();
        if own.members.contains_key(key) {
            return true;
        }
        if own.revoked.contains_key(key) || m.admitted_by.is_empty() {
            return false;
        }
        match v
            .members
            .get(&m.admitted_by)
            .or_else(|| v.revoked.get(&m.admitted_by))
        {
            Some(next) => m = next,
            None => return false,
        }
    }
    false
}
