//! P4 owner-device offline snapshots: one artifact version sealed with ChaCha20-Poly1305 under a
//! key only the owner's devices derive ([super::keys::OwnerDeviceRootKey], never the publish
//! hierarchy), so a phone can show it with no connection and nothing in between can read it.
//!
//! The whole [OfflineSnapshotHeader] is the AEAD's associated data: changing the version, hash,
//! device, epoch or expiry makes the envelope fail to open. [open] checks, in order, the format,
//! the revocation list (fail closed: an unreadable list refuses), expiry, the device and epoch,
//! the AEAD tag and the plaintext hash. [resync] decides what a device does with a snapshot it
//! holds once it is back in touch with the owning machine.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use goat2_contracts::{
    ARTIFACT_OFFLINE_SNAPSHOT_FORMAT, ARTIFACT_OFFLINE_SNAPSHOT_MAX_TTL_MS, ArtifactRecord,
    ArtifactSnapshotErrorCode as Code, ArtifactSnapshotTransport, ArtifactVersionRecord,
    OfflineSnapshotHeader, OfflineSnapshotId,
};
use ring::aead::{Aad, CHACHA20_POLY1305, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use serde::{Deserialize, Serialize};

use super::keys::OfflineSnapshotKey;
use super::revocation::RevocationStore;
use super::{SnapshotError, random_hex_128, refuse, sha256_hex};

/// A sealed snapshot as it is stored on a device: the authenticated header in the clear, the
/// nonce and the ciphertext (with its tag) in base64.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OfflineSnapshotEnvelope {
    pub header: OfflineSnapshotHeader,
    pub nonce: String,
    pub ciphertext: String,
}

/// One version to seal.
pub struct SealRequest<'a> {
    pub artifact: &'a ArtifactRecord,
    pub version: &'a ArtifactVersionRecord,
    pub text: &'a str,
    pub ttl_ms: u64,
}

fn aead_key(
    key: &OfflineSnapshotKey,
    snapshot_id: &OfflineSnapshotId,
) -> Result<LessSafeKey, SnapshotError> {
    let mut bytes = key.content_key(snapshot_id.as_str());
    let unbound = UnboundKey::new(&CHACHA20_POLY1305, &bytes);
    bytes.fill(0);
    unbound
        .map(LessSafeKey::new)
        .map_err(|_| refuse(Code::IoError, "the snapshot key could not be made"))
}

fn aad(header: &OfflineSnapshotHeader) -> Result<Vec<u8>, SnapshotError> {
    serde_json::to_vec(header).map_err(|_| refuse(Code::IoError, "encode"))
}

/// Seals one version for the device `key` belongs to.
pub fn seal(
    key: &OfflineSnapshotKey,
    req: SealRequest<'_>,
    now_ms: u64,
) -> Result<OfflineSnapshotEnvelope, SnapshotError> {
    if req.version.artifact_id != req.artifact.artifact_id {
        return Err(refuse(
            Code::InvalidRequest,
            "the version belongs to another artifact",
        ));
    }
    if sha256_hex(req.text.as_bytes()) != req.version.content_sha256 {
        return Err(refuse(
            Code::IntegrityFailed,
            "the text does not match this version",
        ));
    }
    if req.ttl_ms == 0 || req.ttl_ms > ARTIFACT_OFFLINE_SNAPSHOT_MAX_TTL_MS {
        return Err(refuse(
            Code::InvalidRequest,
            "an offline snapshot lives 1 ms to 30 days",
        ));
    }
    let header = OfflineSnapshotHeader {
        format: ARTIFACT_OFFLINE_SNAPSHOT_FORMAT.into(),
        snapshot_id: OfflineSnapshotId::new(format!(
            "{}{}",
            OfflineSnapshotId::PREFIX,
            random_hex_128()?
        )),
        artifact_id: req.artifact.artifact_id.clone(),
        version: req.version.version,
        version_id: req.version.version_id.clone(),
        kind: req.artifact.kind.clone(),
        title: req.artifact.title.clone(),
        content_sha256: req.version.content_sha256.clone(),
        device_id: key.device_id().to_owned(),
        key_epoch: key.epoch(),
        transport: ArtifactSnapshotTransport::E2eeOwnerDevice,
        created_at_ms: now_ms,
        expires_at_ms: now_ms.saturating_add(req.ttl_ms),
    };
    let mut nonce = [0u8; NONCE_LEN];
    {
        use ring::rand::SecureRandom;
        ring::rand::SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| refuse(Code::IoError, "no system randomness"))?;
    }
    let mut in_out = req.text.as_bytes().to_vec();
    aead_key(key, &header.snapshot_id)?
        .seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(aad(&header)?),
            &mut in_out,
        )
        .map_err(|_| refuse(Code::IoError, "the snapshot could not be sealed"))?;
    Ok(OfflineSnapshotEnvelope {
        header,
        nonce: B64.encode(nonce),
        ciphertext: B64.encode(in_out),
    })
}

/// Opens a sealed snapshot on the device `key` belongs to and returns its text.
pub fn open(
    key: &OfflineSnapshotKey,
    envelope: &OfflineSnapshotEnvelope,
    revocations: &RevocationStore,
    now_ms: u64,
) -> Result<String, SnapshotError> {
    let header = &envelope.header;
    if header.format != ARTIFACT_OFFLINE_SNAPSHOT_FORMAT
        || header.transport != ArtifactSnapshotTransport::E2eeOwnerDevice
        || !header.snapshot_id.is_well_formed()
    {
        return Err(refuse(
            Code::InvalidRequest,
            "not an offline snapshot this build reads",
        ));
    }
    revocations.require_live(header.snapshot_id.as_str(), header.key_epoch)?;
    if now_ms >= header.expires_at_ms {
        return Err(refuse(Code::Expired, "this offline copy expired"));
    }
    if header.device_id != key.device_id() || header.key_epoch != key.epoch() {
        return Err(refuse(
            Code::WrongKey,
            "this offline copy belongs to another device or key",
        ));
    }
    let not_authentic = || {
        refuse(
            Code::IntegrityFailed,
            "this offline copy is damaged or was changed",
        )
    };
    let nonce: [u8; NONCE_LEN] = B64
        .decode(&envelope.nonce)
        .ok()
        .and_then(|n| n.try_into().ok())
        .ok_or_else(not_authentic)?;
    let mut in_out = B64
        .decode(&envelope.ciphertext)
        .map_err(|_| not_authentic())?;
    let plain = aead_key(key, &header.snapshot_id)?
        .open_in_place(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(aad(header)?),
            &mut in_out,
        )
        .map_err(|_| not_authentic())?;
    if sha256_hex(plain) != header.content_sha256 {
        return Err(not_authentic());
    }
    String::from_utf8(plain.to_vec()).map_err(|_| not_authentic())
}

/// What the owning machine says about the artifact now (none: it was deleted).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LatestVersion {
    pub version: u32,
    pub content_sha256: String,
}

/// What a device does with a held snapshot after it reconnects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResyncAction {
    /// Still current: keep it.
    Keep,
    /// A newer version exists: seal that one and drop this one.
    Replace { latest_version: u32 },
    /// Delete the local copy (revoked, expired, artifact gone, or revocation unknown).
    Drop { code: Code },
}

/// Resync rule for one held snapshot. A revocation list that cannot be read drops the copy
/// (fail closed); so do expiry and a deleted artifact. A changed hash at the same version number
/// is treated as a replacement, never trusted as current.
pub fn resync(
    header: &OfflineSnapshotHeader,
    latest: Option<&LatestVersion>,
    revocations: &RevocationStore,
    now_ms: u64,
) -> ResyncAction {
    if let Err(e) = revocations.require_live(header.snapshot_id.as_str(), header.key_epoch) {
        return ResyncAction::Drop { code: e.code };
    }
    if now_ms >= header.expires_at_ms {
        return ResyncAction::Drop {
            code: Code::Expired,
        };
    }
    let Some(latest) = latest else {
        return ResyncAction::Drop {
            code: Code::NotFound,
        };
    };
    if latest.version != header.version || latest.content_sha256 != header.content_sha256 {
        return ResyncAction::Replace {
            latest_version: latest.version,
        };
    }
    ResyncAction::Keep
}
