//! Artifacts P2 and P4 cores (`docs/design/artifacts-p2-p4.md`): immutable published snapshots
//! of one owner-reviewed, redacted version ([published]) and owner-device end-to-end encrypted
//! offline snapshots ([offline]), each with its own key hierarchy ([keys]) and its own fail-closed
//! revocation list ([revocation]).
//!
//! GOAT 1 has no durable artifacts, publishing or offline snapshots, so all of this is new.
//! Nothing here talks to the network: the publish endpoint is a setting that is off by default
//! ([published::PublishEndpoint]).

pub mod keys;
pub mod offline;
pub mod published;
pub mod revocation;
#[cfg(test)]
mod tests;

use goat2_contracts::ArtifactSnapshotErrorCode;
use sha2::{Digest, Sha256};

/// A refusal of the P2-P4 cores: a stable code and fixed text that never quotes artifact text,
/// keys or paths.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{code:?}: {detail}")]
pub struct SnapshotError {
    pub code: ArtifactSnapshotErrorCode,
    pub detail: &'static str,
}

pub(crate) fn refuse(code: ArtifactSnapshotErrorCode, detail: &'static str) -> SnapshotError {
    SnapshotError { code, detail }
}

/// Lowercase hex SHA-256 of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

/// 32 lowercase hex digits from the system CSPRNG (128 bits).
pub(crate) fn random_hex_128() -> Result<String, SnapshotError> {
    use ring::rand::SecureRandom;
    let mut bytes = [0u8; 16];
    ring::rand::SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| refuse(ArtifactSnapshotErrorCode::IoError, "no system randomness"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}
