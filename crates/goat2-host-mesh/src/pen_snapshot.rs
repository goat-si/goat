//! What the host's Pen service reads from a snapshot (moved out of goat2-host's pen_service, PART_HOT): the phone
//! invites' node info, the relays that lost their uplink, and which deliveries wait while the member list is stale.

use goat2_mesh::pen::{PenNode, ServiceFrom, Snapshot, SnapshotRelay};

/// What the phone invites need from a snapshot: this node's id and Noise key and its relays, the ones with an uplink
/// first (in the node's order within each group), so an invite names relays a phone can meet this node on.
pub fn node_info(node: &PenNode, snapshot: &Snapshot) -> Option<crate::phones::NodeInfo> {
    let me = snapshot
        .members
        .iter()
        .find(|m| m.node_id == snapshot.self_id)?;
    Some(crate::phones::NodeInfo {
        channel: node.channel,
        node_id: snapshot.self_id.clone(),
        noise_pub: goat2_mesh::pen::decode_key32(&me.noise_pub)?,
        relays: {
            let mut relays: Vec<&SnapshotRelay> = snapshot.relays.iter().collect();
            relays.sort_by_key(|r| r.uplink != "up");
            relays.into_iter().map(|r| r.url.clone()).collect()
        },
    })
}

/// While the member list is stale (its watch is being opened again), a member's new stream is refused: a node removed
/// meanwhile opens nothing. Phones and pairings do not depend on the snapshot and stay admitted.
pub fn refused_while_stale(stale: bool, from: &ServiceFrom) -> bool {
    stale && matches!(from, ServiceFrom::Member(_))
}

/// The relays that had an uplink in before and lost it in after (connecting, replaced, or gone from the list).
pub fn lost_relays(before: &Snapshot, after: &Snapshot) -> Vec<String> {
    before
        .relays
        .iter()
        .filter(|was| was.uplink == "up")
        .filter(|was| {
            !after
                .relays
                .iter()
                .any(|now| now.url == was.url && now.uplink == "up")
        })
        .map(|was| was.url.clone())
        .collect()
}

#[cfg(test)]
#[path = "pen_snapshot_tests.rs"]
mod tests;
