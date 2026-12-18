//! Account rooms (`/v1/account-room/<account>`, `pen/internal/relayserver/accountroom.go`): devices of one account
//! meet in a room keyed by `(account id, room tag)` and relay opaque encrypted presence frames to each other. A
//! member proves an entitlement for the account (`checkAccountRoomEntitlement`), then answers a 32-byte challenge
//! with its Ed25519 signing key, a signature over [`account_room_challenge_message`] and its 32-byte room tag. The
//! relay caches the latest frame of each publisher key and replays the cache to every joiner.
//!
//! - [`serve_account_room`]: the handler (`serveAccountRoom`), from the HTTP checks to the end of the socket.
//! - [`AccountRooms`]: the registry (`Server.acctRooms`), with [`AccountRooms::kick`] for revocations and
//!   [`AccountRooms::close`] for shutdown.
//! - [`AccountRoomHost`] and the handles it returns: what the handler needs from the relay core (P3-A: socket caps
//!   and queue budgets) and from accounting (P3-C: the account meter and quota), implemented by P3-A's wiring.
//!
//! Owner: lane P3-D.

use crate::route::{self, Route};

mod handshake;
mod ports;
mod registry;
mod session;

pub use ports::{AccountRoomHost, QueueBudget, RoomMeter, RoomQuota, SocketSlot};
pub use registry::AccountRooms;
pub use session::serve_account_room;

/// Domain-separates account room auth signatures (`AccountRoomChallengePrefix`, `accountroom.go:21`).
pub const ACCOUNT_ROOM_CHALLENGE_PREFIX: &str = "pen-account-room-v1";
/// The answer to the challenge: signing key (32), Ed25519 signature (64) and room tag (32) (`accountRoomAnswerLen`).
pub const ACCOUNT_ROOM_ANSWER_LEN: usize = 32 + 64 + 32;
/// The largest presence frame a member may send (`accountRoomMessageMax`); a larger one closes 1009.
pub const ACCOUNT_ROOM_MESSAGE_MAX: usize = 64 << 10;
/// The WebSocket read limit (`ws.SetReadLimit(accountRoomMessageMax + 64)`, `accountroom.go:171`): a message past it
/// is refused by the WebSocket layer with 1009 and reason [`READ_LIMIT_REASON`].
pub const ACCOUNT_ROOM_READ_LIMIT: usize = ACCOUNT_ROOM_MESSAGE_MAX + 64;
/// Members per room (`maxAccountRoomPeers`); one more is refused 4429.
pub const MAX_ACCOUNT_ROOM_PEERS: usize = 256;
/// Publisher keys whose latest frame a room caches (`maxAccountRoomSnapshots`).
pub const MAX_ACCOUNT_ROOM_SNAPSHOTS: usize = 256;
/// Frames a member's outbound queue holds (`accountRoomPeerQueue`). Strictly larger than
/// [`MAX_ACCOUNT_ROOM_SNAPSHOTS`], so replaying the whole cache to a joiner never overflows it.
pub const ACCOUNT_ROOM_PEER_QUEUE: usize = 512;
const _: () = assert!(ACCOUNT_ROOM_PEER_QUEUE > MAX_ACCOUNT_ROOM_SNAPSHOTS);

/// The close reason coder/websocket sends with 1009 when a message passes the read limit: its limit counts one byte
/// more than the one set (`read.go` `SetReadLimit` and `limitReader.Read`), so this names 65601.
const READ_LIMIT_REASON: &str = "read limited at 65601 bytes";

/// The exact bytes a peer joining an account room signs (`AccountRoomChallengeMessage`, `accountroom.go:33-42`):
/// `"pen-account-room-v1" || relayOrigin || 0x00 || accountId || 0x00 || challenge`.
pub fn account_room_challenge_message(
    relay_origin: &str,
    account_id: &str,
    challenge: &[u8],
) -> Vec<u8> {
    let mut m = Vec::with_capacity(
        ACCOUNT_ROOM_CHALLENGE_PREFIX.len()
            + relay_origin.len()
            + 1
            + account_id.len()
            + 1
            + challenge.len(),
    );
    m.extend_from_slice(ACCOUNT_ROOM_CHALLENGE_PREFIX.as_bytes());
    m.extend_from_slice(relay_origin.as_bytes());
    m.push(0);
    m.extend_from_slice(account_id.as_bytes());
    m.push(0);
    m.extend_from_slice(challenge);
    m
}

/// The account id of an account-room path (`accountRoomRoute`, `^/v1/account-room/([^/]+)$`), on the decoded path
/// as [`crate::route::public`] takes it; that shared table is the one source of the rule.
pub fn match_route(path: &str) -> Option<&str> {
    match route::public(path) {
        Route::AccountRoom(account_id) => Some(account_id),
        _ => None,
    }
}

/// `ValidAccountID` (`entitlement.go:54-71`): 1 to 128 ASCII characters, the first in `[A-Za-z0-9]`, the rest in
/// `[A-Za-z0-9._:-]`, and no `..`. P3-C ports the same function for entitlements; the wiring PR keeps one of the
/// two (this copy is private so the handler does not wait on P3-C).
fn valid_account_id(id: &str) -> bool {
    let b = id.as_bytes();
    if b.is_empty() || b.len() > 128 || !b[0].is_ascii_alphanumeric() || id.contains("..") {
        return false;
    }
    b[1..]
        .iter()
        .all(|&c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.' | b':'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn p3d_account_room_constants_match_go() {
        // accountroom.go:19-29 and caps_internal_test.go:47-54.
        assert_eq!(ACCOUNT_ROOM_ANSWER_LEN, 128);
        assert_eq!(ACCOUNT_ROOM_MESSAGE_MAX, 65536);
        assert_eq!(ACCOUNT_ROOM_READ_LIMIT, 65600);
        assert_eq!(
            (
                MAX_ACCOUNT_ROOM_PEERS,
                MAX_ACCOUNT_ROOM_SNAPSHOTS,
                ACCOUNT_ROOM_PEER_QUEUE
            ),
            (256, 256, 512)
        );
        assert_eq!(
            READ_LIMIT_REASON,
            format!("read limited at {} bytes", ACCOUNT_ROOM_READ_LIMIT + 1)
        );
    }

    #[test]
    fn p3d_challenge_message_is_prefix_origin_account_and_challenge_nul_separated() {
        let got = account_room_challenge_message("wss://relay.example", "acct_1", &[1, 2, 3]);
        let mut want = b"pen-account-room-v1wss://relay.example\0acct_1\0".to_vec();
        want.extend_from_slice(&[1, 2, 3]);
        assert_eq!(got, want);
        assert_eq!(
            account_room_challenge_message("", "", &[]),
            b"pen-account-room-v1\0\0".to_vec()
        );
    }

    #[test]
    fn p3d_route_takes_one_non_empty_segment() {
        assert_eq!(match_route("/v1/account-room/acct_1"), Some("acct_1"));
        assert_eq!(match_route("/v1/account-room/a b\n"), Some("a b\n"));
        for p in [
            "/v1/account-room/",
            "/v1/account-room/a/b",
            "/v1/account-room",
            "/v1/node/x",
            "/healthz",
        ] {
            assert_eq!(match_route(p), None, "{p}");
        }
    }

    #[test]
    fn p3d_valid_account_id_matches_go() {
        // entitlement_internal_test.go:273-283.
        let long = "a".repeat(128);
        for good in ["a", "0", "acct_01:abc-2.3", long.as_str()] {
            assert!(valid_account_id(good), "{good:?}");
        }
        let too_long = "a".repeat(129);
        for bad in [
            "",
            "_acct",
            "-acct",
            ".acct",
            ":acct",
            "a@b",
            "acct..1",
            "acct\n1",
            "é",
            too_long.as_str(),
        ] {
            assert!(!valid_account_id(bad), "{bad:?}");
        }
    }
}
