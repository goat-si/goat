//! The `g2s2` envelope of an artifact link (GOAT Artifacts P2): `g2s2.<claims>.<tag>`, HMAC-SHA256 over
//! the encoded claims under a key and a domain of its own, so a `g2s1` thread link never opens an
//! artifact and the reverse. It names one published snapshot and its times. Whether that snapshot is
//! still live is not in it: the snapshot store decides at every read.
//!
//! The same snapshot always gives the same envelope, so a link can be copied again without being kept.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use goat2_contracts::{PublishedSnapshotId, PublishedSnapshotRecord};
use hmac::Mac as _;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::secrets::store::SecretStore;

pub const ARTIFACT_LINK_VERSION: &str = "g2s2";
/// Longest envelope that is looked at.
pub const MAX_ARTIFACT_LINK_BYTES: usize = 512;

const DOMAIN: &[u8] = b"goat2-artifact-share-v2\0";
const SECRET_NAME: &str = "artifact-share-links";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Claims {
    v: u8,
    snapshot: PublishedSnapshotId,
    iat_ms: u64,
    exp_ms: u64,
}

/// Signs and checks artifact links.
pub struct ArtifactLinkSigner(Zeroizing<Vec<u8>>);

impl std::fmt::Debug for ArtifactLinkSigner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ArtifactLinkSigner(<redacted>)")
    }
}

impl ArtifactLinkSigner {
    pub fn from_secret_store(store: &dyn SecretStore) -> Option<Self> {
        let key = Zeroizing::new(store.get_or_create_random(SECRET_NAME, 32).ok()?);
        (key.len() == 32).then_some(Self(key))
    }

    fn mac(&self, claims: &str) -> Option<hmac::Hmac<sha2::Sha256>> {
        let key = <&[u8; 32]>::try_from(self.0.as_slice()).ok()?;
        let mut mac = crate::hmac_key::hmac_sha256(key);
        mac.update(DOMAIN);
        mac.update(claims.as_bytes());
        Some(mac)
    }

    /// The envelope of one live snapshot.
    pub fn sign(&self, record: &PublishedSnapshotRecord) -> Option<String> {
        let claims = serde_json::to_vec(&Claims {
            v: 2,
            snapshot: record.snapshot_id.clone(),
            iat_ms: record.created_at_ms,
            exp_ms: record.expires_at_ms,
        })
        .ok()?;
        let claims = URL_SAFE_NO_PAD.encode(claims);
        let tag = URL_SAFE_NO_PAD.encode(self.mac(&claims)?.finalize().into_bytes());
        Some(format!("{ARTIFACT_LINK_VERSION}.{claims}.{tag}"))
    }

    /// The snapshot an envelope names, when its tag holds and it has not run out. The tag is compared
    /// in constant time before any claim is parsed.
    pub fn verify(&self, link: &str, now_ms: u64) -> Option<PublishedSnapshotId> {
        if link.len() > MAX_ARTIFACT_LINK_BYTES || !link.is_ascii() {
            return None;
        }
        let mut parts = link.split('.');
        let (version, claims, tag) = (parts.next()?, parts.next()?, parts.next()?);
        if version != ARTIFACT_LINK_VERSION || parts.next().is_some() {
            return None;
        }
        let tag = URL_SAFE_NO_PAD.decode(tag).ok()?;
        self.mac(claims)?.verify_slice(&tag).ok()?;
        let claims: Claims = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(claims).ok()?).ok()?;
        (claims.v == 2
            && claims.snapshot.is_well_formed()
            && claims.iat_ms < claims.exp_ms
            && now_ms < claims.exp_ms)
            .then_some(claims.snapshot)
    }
}
