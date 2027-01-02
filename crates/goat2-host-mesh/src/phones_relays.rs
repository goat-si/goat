//! Which of this machine's relays a pairing QR names.

use super::{NodeInfo, PenChannel};
use goat2_mesh::pen::SnapshotRelay;
use goat2_mesh::relay_health::{RelayCandidate, RelayRole, RelaySelector};
use goat2_pen_proto::relay_roles::RelayRoles;
use goat2_pen_proto::wire::{ChannelTag, compiled_relays};

/// The most relays a pairing QR carries.
const QR_RELAYS: usize = 2;

fn tag(channel: PenChannel) -> ChannelTag {
    match channel {
        PenChannel::Release => ChannelTag::Release,
        PenChannel::Dev => ChannelTag::Dev,
    }
}

/// The relays a phone of this channel may dial (R-A): the one list the Pen node and the phone's own transport use too.
pub fn allowed_relays(channel: PenChannel) -> Vec<String> {
    compiled_relays(tag(channel))
}

/// A relay's host as both lists compare it: lowercase, without the scheme and :443.
fn relay_host(url: &str) -> Option<String> {
    let lower = url.trim().to_ascii_lowercase();
    let rest = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("wss://"))?;
    let host = rest.strip_suffix(":443").unwrap_or(rest);
    (!host.is_empty() && !host.contains(['/', '@', ':', '?'])).then(|| host.to_owned())
}

/// The relays an invite of `node` names. When `node` came from [`crate::pen_snapshot::node_info`],
/// live snapshot uplinks and live [`RelaySelector`] EWMA/circuit-breaker health are consulted so
/// a working `up` standby is never re-sorted behind down or open-circuit primaries; otherwise
/// falls back to static primary-first ordering.
pub(super) fn for_invite(node: &NodeInfo) -> Vec<&str> {
    let allowed = allowed_relays(node.channel);
    let (roles, _) =
        crate::pen_snapshot::effective_roles_for(Some(node.channel), &node.node_id, None);
    if let Some(observed) =
        crate::pen_snapshot::snapshot_relays_for(Some(node.channel), &node.node_id)
        && observed.len() == node.relays.len()
        && node
            .relays
            .iter()
            .all(|u| observed.iter().any(|r| &r.url == u))
    {
        let (selector, now_ms) =
            crate::pen_snapshot::observed_relay_health_for(Some(node.channel), &node.node_id)
                .unwrap_or_else(|| (RelaySelector::default(), 0));
        return select_ranked_refs(&node.relays, &observed, &allowed, &roles, &selector, now_ms);
    }
    select(&node.relays, &allowed, &roles)
}

/// Filter `configured` (already ranked by [`crate::pen_snapshot::node_info`]) against `allowed`,
/// deduplicated by relay host, preserving the uplink- and health-aware ranking via
/// [`select_with_health`] so an `up` standby outranks down or open-circuit primaries without
/// re-sorting by role alone.
fn select_ranked_refs<'a>(
    configured: &'a [String],
    observed: &[SnapshotRelay],
    allowed: &[String],
    roles: &RelayRoles,
    selector: &RelaySelector,
    now_ms: u64,
) -> Vec<&'a str> {
    let picked = select_with_health(observed, allowed, roles, selector, now_ms);
    picked
        .iter()
        .filter_map(|url| configured.iter().find(|c| *c == url).map(String::as_str))
        .collect()
}

/// The first [`QR_RELAYS`] of the machine's relays a phone may dial, each host once. The primary ones come first in the
/// machine's order, so a standby relay never takes a primary one's place. A phone reads roles from its own build.
fn select<'a>(configured: &'a [String], allowed: &[String], roles: &RelayRoles) -> Vec<&'a str> {
    let allowed: Vec<String> = allowed.iter().filter_map(|r| relay_host(r)).collect();
    let mut seen: Vec<String> = Vec::new();
    let mut relays: Vec<&str> = Vec::new();
    for r in configured {
        if let Some(host) = relay_host(r)
            && allowed.contains(&host)
            && !seen.contains(&host)
        {
            seen.push(host);
            relays.push(r);
        }
    }
    relays.sort_by_key(|r| roles.is_standby(r));
    relays.truncate(QR_RELAYS);
    relays
}

/// Health-scored invite relay selection: filters against `allowed` (deduplicated by relay host),
/// ranks via [`RelaySelector`] so healthy `up` standbys outrank down or open-circuit primaries
/// while healthy primaries still outrank standbys, and caps at [`QR_RELAYS`].
pub fn select_with_health(
    relays: &[SnapshotRelay],
    allowed: &[String],
    roles: &RelayRoles,
    selector: &RelaySelector,
    now_ms: u64,
) -> Vec<String> {
    let allowed_hosts: Vec<String> = allowed.iter().filter_map(|r| relay_host(r)).collect();
    let mut seen: Vec<String> = Vec::new();
    let mut candidates: Vec<RelayCandidate> = Vec::new();
    for r in relays {
        if let Some(host) = relay_host(&r.url)
            && allowed_hosts.contains(&host)
            && !seen.contains(&host)
        {
            seen.push(host);
            let role = if roles.is_standby(&r.url) {
                RelayRole::Standby
            } else {
                RelayRole::Primary
            };
            candidates.push(RelayCandidate::from_snapshot(r, role));
        }
    }
    selector
        .rank_candidates(&candidates, now_ms)
        .into_iter()
        .take(QR_RELAYS)
        .map(|r| r.url)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_pen_proto::relay_roles::RelayRole;

    const A: &str = "https://a.example";
    const B: &str = "https://b.example";
    const S: &str = "https://s.example";

    fn list(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| (*x).to_owned()).collect()
    }

    #[test]
    fn a_qr_names_primary_relays_first_and_a_standby_one_only_in_a_free_place() {
        let allowed = list(&[S, A, B]);
        let mut roles = RelayRoles::new();
        roles.set(S, RelayRole::Standby);
        for (configured, want) in [
            (&[S, B, A][..], &[B, A][..]),
            (&[S, A], &[A, S]),
            (&[S], &[S]),
            (
                &["wss://S.example:443", "https://other.example", A],
                &[A, "wss://S.example:443"],
            ),
            (&[A, "wss://A.example", B], &[A, B]),
        ] {
            assert_eq!(select(&list(configured), &allowed, &roles), want);
        }
        // without roles the machine's order stands
        assert_eq!(
            select(&list(&[S, B, A]), &allowed, &RelayRoles::new()),
            [S, B]
        );
    }

    #[test]
    fn health_scored_qr_selection_promotes_healthy_standby_over_down_or_open_primaries() {
        let allowed = list(&[S, A, B]);
        let mut roles = RelayRoles::new();
        roles.set(S, RelayRole::Standby);
        let mut selector = RelaySelector::default();
        for _ in 0..3 {
            selector.record_failure(A, 1_000);
        }
        let relays = vec![
            SnapshotRelay {
                url: A.into(),
                uplink: "up".into(),
            },
            SnapshotRelay {
                url: B.into(),
                uplink: "connecting".into(),
            },
            SnapshotRelay {
                url: S.into(),
                uplink: "up".into(),
            },
        ];
        let picked = select_with_health(&relays, &allowed, &roles, &selector, 1_500);
        assert_eq!(picked[0], S);
        assert_eq!(picked.len(), 2);

        // Production `for_invite` path preserves live health (open-circuit primary A demoted)
        // and preserves an `up` standby ahead of two down primaries without re-sorting by role.
        let ranked_urls: Vec<String> = vec![S.into(), A.into(), B.into()];
        let health_refs =
            select_ranked_refs(&ranked_urls, &relays, &allowed, &roles, &selector, 1_500);
        assert_eq!(health_refs[0], S);
        assert_eq!(health_refs.len(), 2);

        let down_primaries = vec![
            SnapshotRelay {
                url: A.into(),
                uplink: "down".into(),
            },
            SnapshotRelay {
                url: B.into(),
                uplink: "connecting".into(),
            },
            SnapshotRelay {
                url: S.into(),
                uplink: "up".into(),
            },
        ];
        let refs = select_ranked_refs(
            &ranked_urls,
            &down_primaries,
            &allowed,
            &roles,
            &RelaySelector::default(),
            0,
        );
        assert_eq!(refs[0], S);
        assert_eq!(refs.len(), 2);
    }
}
