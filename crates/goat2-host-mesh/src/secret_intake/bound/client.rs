//! Sender-side helpers for sealing version 2 destination-bound secret envelopes.

use goat2_contracts::{
    SealedSecretEnvelopeV2, SecretIntakeOfferV2, SecretRouteTrust, SecretRouteTrustKind as Kind,
};
use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::secret_seal::{SealError, v2};

use super::wire;
use super::{Binding, IntakeError};

/// Verifies a sender-side route before requesting or sealing a v2 secret envelope.
///
/// Refuses `hub_web_relayed`, `unverified`, `direct_unpinned_sas`, `local`, unknown kinds, and
/// any relayed/forwarded route without Pen Lock verified on.
pub fn check_sender_route(route: &SecretRouteTrust) -> Result<(), IntakeError> {
    let pen_locked = route.pen_lock_enabled == Some(true);
    let allowed = match &route.kind {
        Kind::DirectEncrypted => true,
        Kind::PenRelaySealed | Kind::HubForwardedSealed => pen_locked,
        Kind::HubWebRelayed
        | Kind::DirectUnpinnedSas
        | Kind::Unverified
        | Kind::Local
        | Kind::Unknown(_) => false,
    };
    if allowed {
        Ok(())
    } else {
        Err(IntakeError::RouteRefused)
    }
}

/// Verifies a target-signed v2 offer against the Pen-handshake `peer_node_id` and expected
/// `approved` binding BEFORE any caller consumes a `SecretRef`.
pub fn verify_offer_wire(
    wire_offer: &SecretIntakeOfferV2,
    peer_node_id: &str,
    approved: &Binding,
) -> Result<v2::VerifiedOffer, SealError> {
    let offer = wire::offer_from_wire(wire_offer)?;
    v2::verify_offer(offer, peer_node_id, approved)
}

/// Seals `plaintext` for a verified offer with `me`'s Ed25519 identity.
pub fn seal_verified_wire(
    verified: &v2::VerifiedOffer,
    me: &PenIdentity,
    plaintext: &[u8],
) -> Result<SealedSecretEnvelopeV2, SealError> {
    let device_id = me.node_id();
    let envelope = v2::seal(verified, &device_id, me.sign_pub(), plaintext, |msg| {
        Ok(me.sign_ed25519(msg)?)
    })?;
    Ok(wire::envelope_to_wire(&envelope))
}

/// Verifies a target-signed v2 offer against the Pen-handshake `peer_node_id` and expected
/// `approved` binding, then seals `plaintext` with `me`'s Ed25519 identity.
pub fn verify_and_seal(
    wire_offer: &SecretIntakeOfferV2,
    peer_node_id: &str,
    approved: &Binding,
    me: &PenIdentity,
    plaintext: &[u8],
) -> Result<SealedSecretEnvelopeV2, SealError> {
    let verified = verify_offer_wire(wire_offer, peer_node_id, approved)?;
    seal_verified_wire(&verified, me, plaintext)
}
