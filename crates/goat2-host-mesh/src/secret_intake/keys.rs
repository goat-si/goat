//! Where the intake gets its keys: this machine's Pen identity and the signing keys of paired phones.

use std::path::PathBuf;
use std::sync::Arc;

use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::node_identity;
use zeroize::Zeroizing;

use crate::phones::Phones;

pub trait IntakeKeys: Send + Sync {
    /// The identity that signs offers. None on a machine that never joined Pen.
    fn host_identity(&self) -> Option<PenIdentity>;
    /// The signing key pinned for a phone that is still listed, as base64url.
    fn device_sign_pub(&self, id: &str, noise_pub: &str) -> Option<String>;
}

pub struct HostKeys {
    pub pen_home: PathBuf,
    pub phones: Arc<Phones>,
}

impl HostKeys {
    /// This machine's public keys, for the check with six digits.
    pub fn machine_keys(&self) -> Option<goat2_pen_proto::machine_check::MachineKeys> {
        self.host_identity()
            .map(|id| goat2_pen_proto::machine_check::MachineKeys {
                sign_pub: *id.sign_pub(),
                noise_pub: *id.noise_pub(),
            })
    }
}

impl IntakeKeys for HostKeys {
    /// Read for each offer, so that this process does not hold the private key and a new identity is picked up.
    fn host_identity(&self) -> Option<PenIdentity> {
        let bytes = match std::fs::read(self.pen_home.join(node_identity::FILE)) {
            Ok(bytes) => Zeroizing::new(bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
            Err(error) => {
                tracing::warn!(%error, "the Pen identity could not be read");
                return None;
            }
        };
        node_identity::decode(&bytes)
            .inspect_err(|error| tracing::warn!(%error, "the Pen identity was refused"))
            .ok()
    }

    fn device_sign_pub(&self, id: &str, noise_pub: &str) -> Option<String> {
        self.phones.sign_pub_for(id, noise_pub)
    }
}
