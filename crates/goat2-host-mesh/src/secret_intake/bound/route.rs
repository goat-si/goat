//! Which routes may carry a version 2 answer. Everything that is not listed is refused.

use goat2_contracts::{SecretRouteTrust, SecretRouteTrustKind as Kind};

use super::BoundSender;
use crate::secret_intake::{Ingress, IntakeError};

/// The device's own Pen session ends at this host, so nobody in between reads or changes the frame. A phone behind
/// another machine is known here only through that machine, so this needs Pen Lock, which lets no machine into the mesh
/// without the owner's signature. A page that another machine serves is never enough: that machine sees the value.
pub(super) fn check(sender: &BoundSender<'_>) -> Result<(), IntakeError> {
    let SecretRouteTrust {
        kind,
        pen_lock_enabled,
        ..
    } = sender.route;
    let pen_locked = *pen_lock_enabled == Some(true);
    let forwarded = match sender.ingress {
        Ingress::PairedDevice { .. } => false,
        Ingress::Peer {
            node_id, device_id, ..
        } => node_id != device_id,
    };
    let allowed = match kind {
        Kind::DirectEncrypted => !forwarded,
        Kind::PenRelaySealed => !forwarded && pen_locked,
        Kind::HubForwardedSealed => forwarded && pen_locked,
        // Local has no sealed envelope: the window of this computer hands the value over itself.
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
