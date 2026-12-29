//! Slack Socket Mode leases: key `slack.socket/<connectionId>`, Slack error texts and the wire state.
//!
//! The lease rules live in [`goat2_control::lease_client`].

use goat2_contracts::SlackLeaseState;
pub use goat2_control::lease_client::{
    InMemoryLeaseBackend as InMemoryControlLeaseBackend, LeaseBackend as SlackLeaseBackend,
    LeaseError,
};
use goat2_control::lease_client::{
    LeaseCoordinator, LeaseLabel, LeasePlatform, LeaseSnapshot, lease_key,
};

/// Default TTL (milliseconds) for a Slack Socket Mode control lease.
pub const DEFAULT_SLACK_LEASE_TTL_MS: u64 = 15_000;

/// Coordinates `slack.socket/<connectionId>` ownership and monotonic `lease_seq` fencing.
pub type SlackLeaseCoordinator = LeaseCoordinator<SlackLease>;

/// Slack's part of the shared lease client.
pub struct SlackLease;

impl LeasePlatform for SlackLease {
    const KEY_PREFIX: &'static str = "slack.socket";
    const LABEL: LeaseLabel = LeaseLabel {
        lease: "slack socket lease",
        fence: "slack lease fence",
    };
    const DEFAULT_TTL_MS: u64 = DEFAULT_SLACK_LEASE_TTL_MS;
    type State = SlackLeaseState;

    fn state(snapshot: LeaseSnapshot) -> SlackLeaseState {
        SlackLeaseState {
            connection_id: snapshot.connection_id,
            lease_key: snapshot.lease_key,
            holder_machine_id: snapshot.holder_machine_id,
            lease_seq: snapshot.lease_seq,
            acquired_at_ms: snapshot.acquired_at_ms,
            expires_at_ms: snapshot.expires_at_ms,
            active: snapshot.active,
        }
    }
}

/// Canonical control-record lease key for a Slack Socket Mode connection.
pub fn slack_socket_lease_key(connection_id: &str) -> String {
    lease_key::<SlackLease>(connection_id)
}

#[cfg(test)]
mod lease_tests {
    use super::*;

    /// Every labelled error text, in one fixed order.
    fn error_texts() -> [String; 5] {
        let leases = SlackLeaseCoordinator::in_memory();
        let refused = |holder, seq, now| {
            leases
                .verify_fence("c1", holder, seq, now)
                .unwrap_err()
                .to_string()
        };
        let not_held = refused("mac-a", 1, 1_000);
        assert_eq!(leases.acquire("c1", "mac-a", 1_000).unwrap().lease_seq, 1);
        let held = leases.acquire("c1", "mac-b", 2_000).unwrap_err();
        [
            not_held,
            held.to_string(),
            refused("mac-a", 0, 2_000),
            refused("mac-b", 1, 2_000),
            refused("mac-a", 1, 16_000),
        ]
    }

    #[test]
    fn errors_name_the_platform() {
        assert_eq!(
            error_texts(),
            [
                "slack socket lease is not held",
                "slack socket lease is currently held by mac-a (fence 1)",
                "stale slack lease fence 0 (current: Some(1))",
                "slack socket lease holder mismatch: expected mac-b, actual mac-a",
                "slack lease fence 1 expired at 16000 (now 16000)",
            ]
        );
    }

    #[test]
    fn wire_state_keeps_the_acquire_time_and_reports_a_release() {
        let leases = SlackLeaseCoordinator::in_memory();
        leases.acquire("c1", "mac-a", 1_000).unwrap();
        let held = SlackLeaseState {
            connection_id: "c1".to_owned(),
            lease_key: "slack.socket/c1".to_owned(),
            holder_machine_id: Some("mac-a".to_owned()),
            lease_seq: 1,
            acquired_at_ms: Some(1_000),
            expires_at_ms: Some(17_000),
            active: true,
        };
        assert_eq!(leases.renew("c1", "mac-a", 1, 2_000).unwrap(), held);
        assert_eq!(leases.state("c1", 2_000).unwrap(), Some(held.clone()));

        leases.release("c1", "mac-a", 1, 3_000).unwrap();
        let released = SlackLeaseState {
            holder_machine_id: None,
            acquired_at_ms: None,
            expires_at_ms: None,
            active: false,
            ..held
        };
        assert_eq!(leases.state("c1", 3_000).unwrap(), Some(released));
    }
}
