//! Telegram single-leader leases: key `telegram.conn/<id>`, Telegram error texts and state.
//!
//! The lease rules live in [`goat2_control::lease_client`].

use goat2_control::lease_client::{
    LeaseCoordinator, LeaseLabel, LeasePlatform, LeaseSnapshot, lease_key,
};

/// Default TTL (ms) for a Telegram single-leader connection lease.
pub const DEFAULT_TELEGRAM_LEASE_TTL_MS: u64 = 15_000;

/// Coordinates single-leader `telegram.conn/<id>` leases and monotonic fencing tokens.
pub type TelegramLeaseCoordinator = LeaseCoordinator<TelegramLease>;

/// Snapshot of a `telegram.conn/<id>` lease.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TelegramLeaseState {
    pub connection_id: String,
    pub lease_key: String,
    pub holder_machine_id: Option<String>,
    pub lease_seq: u64,
    pub expires_at_ms: Option<u64>,
    pub active: bool,
}

/// Telegram's part of the shared lease client.
pub struct TelegramLease;

impl LeasePlatform for TelegramLease {
    const KEY_PREFIX: &'static str = "telegram.conn";
    const LABEL: LeaseLabel = LeaseLabel {
        lease: "telegram lease",
        fence: "telegram lease fence",
    };
    const DEFAULT_TTL_MS: u64 = DEFAULT_TELEGRAM_LEASE_TTL_MS;
    type State = TelegramLeaseState;

    fn state(snapshot: LeaseSnapshot) -> TelegramLeaseState {
        TelegramLeaseState {
            connection_id: snapshot.connection_id,
            lease_key: snapshot.lease_key,
            holder_machine_id: snapshot.holder_machine_id,
            lease_seq: snapshot.lease_seq,
            expires_at_ms: snapshot.expires_at_ms,
            active: snapshot.active,
        }
    }
}

/// Canonical single-leader lease key for a Telegram connection.
pub fn telegram_connection_lease_key(connection_id: &str) -> String {
    lease_key::<TelegramLease>(connection_id)
}

#[cfg(test)]
mod lease_tests {
    use super::*;

    /// Every labelled error text, in one fixed order.
    fn error_texts() -> [String; 5] {
        let leases = TelegramLeaseCoordinator::in_memory();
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
                "telegram lease is not held",
                "telegram lease is currently held by mac-a (fence 1)",
                "stale telegram lease fence 0 (current: Some(1))",
                "telegram lease holder mismatch: expected mac-b, actual mac-a",
                "telegram lease fence 1 expired at 16000 (now 16000)",
            ]
        );
    }

    #[test]
    fn state_carries_the_platform_key() {
        let leases = TelegramLeaseCoordinator::in_memory();
        leases.acquire("c1", "mac-a", 1_000).unwrap();
        let held = TelegramLeaseState {
            connection_id: "c1".to_owned(),
            lease_key: "telegram.conn/c1".to_owned(),
            holder_machine_id: Some("mac-a".to_owned()),
            lease_seq: 1,
            expires_at_ms: Some(17_000),
            active: true,
        };
        assert_eq!(leases.renew("c1", "mac-a", 1, 2_000).unwrap(), held);
    }
}
