//! Uplink challenge answer signed by a node identity (`/v1/node` authentication).
//!
//! Owner: lane P1-A (proto). Ports: `pen/internal/relay/uplink.go:217-221` (`AnswerChallenge`) over
//! `pen/internal/wire/wire.go:114-124` (`ChallengeMessage`), and the relay's check
//! `pen/internal/relayserver/relayserver.go:1782-1788` (`authenticate`).

use crate::identity::{IdentityError, PenIdentity, node_id, verify_ed25519};
use crate::wire::challenge_message;

/// The relay's challenge length (`relayserver.go:38`).
pub const CHALLENGE_LEN: usize = 32;

/// An answer is `signPub || Ed25519 signature` (`relayserver.go` `answerLen`).
pub const ANSWER_LEN: usize = 96;

/// `relay.AnswerChallenge`: the node signs `"pen-relay-v1" || relayOrigin || nodeId || challenge` with its identity and
/// answers `signPub || sig`. `relay_origin` is the canonical origin of the relay URL the uplink dialed.
pub fn answer(
    identity: &PenIdentity,
    relay_origin: &str,
    challenge: &[u8],
) -> Result<Vec<u8>, IdentityError> {
    let message = challenge_message(relay_origin, &identity.node_id(), challenge);
    let sig = identity.sign_ed25519(&message)?;
    let mut out = Vec::with_capacity(ANSWER_LEN);
    out.extend_from_slice(identity.sign_pub());
    out.extend_from_slice(&sig);
    Ok(out)
}

/// The relay's check of an answer for the uplink of `node_id` (`relayserver.go:1782-1784`): 96 bytes, a signing key that
/// hashes to that node id, and a valid signature over the challenge message. A failure closes the uplink 4403.
pub fn verify(answer: &[u8], relay_origin: &str, node: &str, challenge: &[u8]) -> bool {
    if answer.len() != ANSWER_LEN {
        return false;
    }
    let mut sign_pub = [0u8; 32];
    sign_pub.copy_from_slice(&answer[..32]);
    node_id(&sign_pub) == node
        && verify_ed25519(
            &sign_pub,
            &challenge_message(relay_origin, node, challenge),
            &answer[32..],
        )
        .is_ok()
}
