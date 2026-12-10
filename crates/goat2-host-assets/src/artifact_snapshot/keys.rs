//! Two separate key hierarchies (P2 and P4 never share a key):
//!
//! - [PublishRootKey] -> [PublishSigningKey] (HKDF-SHA256, salt `goat2/artifacts/publish/v1`):
//!   authenticates published snapshot manifests on this machine. A published snapshot is not
//!   encrypted end to end; the publishing service reads it (TLS only).
//! - [OwnerDeviceRootKey] -> [OfflineSnapshotKey] per owner device and key epoch -> one content key
//!   per snapshot (HKDF-SHA256, salt `goat2/artifacts/offline-snapshot/v1`): seals offline
//!   snapshots with ChaCha20-Poly1305.
//!
//! The two roots are different types with no conversion between them, and even the same 32 bytes
//! used as both roots derive different keys (different salts), so an offline envelope never opens
//! with publish material and the reverse.
//!
//! Key material is never printed (`Debug` shows `<redacted>`) and is zeroed on drop.

use ring::hkdf;

use super::{SnapshotError, refuse};
use goat2_contracts::ArtifactSnapshotErrorCode;

const PUBLISH_SALT: &[u8] = b"goat2/artifacts/publish/v1";
const OFFLINE_SALT: &[u8] = b"goat2/artifacts/offline-snapshot/v1";

struct Len32;

impl hkdf::KeyType for Len32 {
    fn len(&self) -> usize {
        32
    }
}

fn derive(ikm: &[u8; 32], salt: &[u8], info: &[&[u8]]) -> [u8; 32] {
    let prk = hkdf::Salt::new(hkdf::HKDF_SHA256, salt).extract(ikm);
    let mut out = [0u8; 32];
    // 32 bytes is far below HKDF-SHA256's 255 * 32 byte limit, so expand and fill cannot fail.
    if let Ok(okm) = prk.expand(info, Len32) {
        let _ = okm.fill(&mut out);
    }
    out
}

fn random_32() -> Result<[u8; 32], SnapshotError> {
    use ring::rand::SecureRandom;
    let mut bytes = [0u8; 32];
    ring::rand::SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| refuse(ArtifactSnapshotErrorCode::IoError, "no system randomness"))?;
    Ok(bytes)
}

fn wipe(bytes: &mut [u8; 32]) {
    bytes.fill(0);
    // Keeps the zeroing from being optimised away for a value about to be dropped.
    std::hint::black_box(bytes);
}

macro_rules! secret_key {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        pub struct $name([u8; 32]);

        impl std::fmt::Debug for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(concat!(stringify!($name), "(<redacted>)"))
            }
        }

        impl Drop for $name {
            fn drop(&mut self) {
                wipe(&mut self.0);
            }
        }
    };
}

secret_key!(
    /// Root of the publish hierarchy (one per machine; kept in the host's secret store).
    PublishRootKey
);
secret_key!(
    /// Authenticates published snapshot manifests (HMAC-SHA256).
    PublishSigningKey
);
secret_key!(
    /// Root of the owner-device offline snapshot hierarchy (shared only among the owner's devices).
    OwnerDeviceRootKey
);

impl PublishRootKey {
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    pub fn generate() -> Result<Self, SnapshotError> {
        random_32().map(Self)
    }

    pub fn signing_key(&self) -> PublishSigningKey {
        PublishSigningKey(derive(&self.0, PUBLISH_SALT, &[b"manifest-hmac"]))
    }
}

impl PublishSigningKey {
    pub(crate) fn hmac_key(&self) -> ring::hmac::Key {
        ring::hmac::Key::new(ring::hmac::HMAC_SHA256, &self.0)
    }

    #[cfg(test)]
    pub(crate) fn raw(&self) -> [u8; 32] {
        self.0
    }
}

impl OwnerDeviceRootKey {
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    pub fn generate() -> Result<Self, SnapshotError> {
        random_32().map(Self)
    }

    /// The key one owner device seals and opens its offline snapshots with in `epoch`.
    pub fn device_key(&self, device_id: &str, epoch: u32) -> OfflineSnapshotKey {
        let key = derive(
            &self.0,
            OFFLINE_SALT,
            &[
                b"device:",
                device_id.as_bytes(),
                b":epoch:",
                &epoch.to_be_bytes(),
            ],
        );
        OfflineSnapshotKey {
            device_id: device_id.to_owned(),
            epoch,
            key: DeviceKey(key),
        }
    }
}

secret_key!(DeviceKey);

/// One owner device's offline snapshot key for one epoch.
#[derive(Debug)]
pub struct OfflineSnapshotKey {
    device_id: String,
    epoch: u32,
    key: DeviceKey,
}

impl OfflineSnapshotKey {
    pub fn device_id(&self) -> &str {
        &self.device_id
    }

    pub fn epoch(&self) -> u32 {
        self.epoch
    }

    /// The ChaCha20-Poly1305 key of one snapshot.
    pub(crate) fn content_key(&self, snapshot_id: &str) -> [u8; 32] {
        derive(
            &self.key.0,
            OFFLINE_SALT,
            &[b"snapshot:", snapshot_id.as_bytes()],
        )
    }

    /// A key that sits where an offline key would but was derived on the publish path (tests of
    /// key separation only).
    #[cfg(test)]
    pub(crate) fn from_raw_for_test(device_id: &str, epoch: u32, key: [u8; 32]) -> Self {
        Self {
            device_id: device_id.to_owned(),
            epoch,
            key: DeviceKey(key),
        }
    }

    #[cfg(test)]
    pub(crate) fn raw(&self) -> [u8; 32] {
        self.key.0
    }
}
