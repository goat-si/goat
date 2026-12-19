//! `identity.json`: `{signSeed, noisePriv}` (lenient base64url, as Go's `ident.B64` reads them), and the node identity
//! made from it with `from_seeds` (never the phone's seed rule).
//!
//! Owner: lane P1-B (store + mesh). Ports: `pen/internal/state/state.go` (`LoadIdentity`, `EnsureIdentity*`).

use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::mesh::b64;
use goat2_pen_proto::strictjson::{Fields, Value};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::dirs::Home;
use crate::error::{Result, StoreError};

/// The file name.
pub const IDENTITY_FILE: &str = "identity.json";

/// `identityFile`.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct IdentityFile {
    pub sign_seed: String,
    pub noise_priv: String,
}

impl std::fmt::Debug for IdentityFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IdentityFile").finish_non_exhaustive()
    }
}

impl Zeroize for IdentityFile {
    fn zeroize(&mut self) {
        self.sign_seed.zeroize();
        self.noise_priv.zeroize();
    }
}

impl Drop for IdentityFile {
    fn drop(&mut self) {
        self.zeroize();
    }
}

impl ZeroizeOnDrop for IdentityFile {}

const NAMES: &[&str] = &["signSeed", "noisePriv"];

impl IdentityFile {
    /// Go's `json.Unmarshal` into `identityFile`.
    pub fn from_value(v: &Value) -> Result<Self> {
        let f = Fields::of(v, NAMES).map_err(|e| StoreError::json(IDENTITY_FILE, e))?;
        let g = |n| f.string(n).map_err(|e| StoreError::json(IDENTITY_FILE, e));
        // Populate incrementally so `Drop` still wipes `sign_seed` if `noisePriv` fails.
        let mut out = IdentityFile::default();
        out.sign_seed = g("signSeed")?;
        out.noise_priv = g("noisePriv")?;
        Ok(out)
    }

    /// The file's JSON.
    pub fn to_value(&self) -> Value {
        Value::Object(vec![
            ("signSeed".into(), Value::str(&self.sign_seed)),
            ("noisePriv".into(), Value::str(&self.noise_priv)),
        ])
    }

    /// The file of `id`.
    pub fn of(id: &PenIdentity) -> Self {
        IdentityFile {
            sign_seed: b64::encode(id.sign_seed()),
            noise_priv: b64::encode(id.noise_priv()),
        }
    }

    /// `ident.FromSeeds` of the decoded seeds.
    pub fn identity(&self) -> Result<PenIdentity> {
        // Decode directly into zeroizing, preallocated buffers so every error path (corrupt
        // base64, wrong length, or invalid key material) wipes any bytes already decoded.
        let seed_raw = b64::decode_zeroizing(&self.sign_seed);
        let np_raw = b64::decode_zeroizing(&self.noise_priv);
        let (Some(seed_raw), Some(np_raw)) = (seed_raw, np_raw) else {
            return Err(StoreError::Refused(
                "state: identity.json is corrupt".into(),
            ));
        };
        if seed_raw.len() != 32 || np_raw.len() != 32 {
            return Err(StoreError::Refused("ident: bad key length".into()));
        }
        let mut seed = Zeroizing::new([0u8; 32]);
        let mut np = Zeroizing::new([0u8; 32]);
        seed.copy_from_slice(&seed_raw);
        np.copy_from_slice(&np_raw);
        PenIdentity::from_seeds(*seed, *np).map_err(|e| StoreError::Refused(e.to_string()))
    }
}

impl Home {
    /// `LoadIdentity`: `None` when there is no identity.json.
    pub fn load_identity(&self) -> Result<Option<PenIdentity>> {
        match self.read_json(IDENTITY_FILE)? {
            None => Ok(None),
            Some(v) => IdentityFile::from_value(&v)?.identity().map(Some),
        }
    }

    /// `EnsureIdentity`: loads the identity or creates one; `true` when it was created.
    pub fn ensure_identity(&self) -> Result<(PenIdentity, bool)> {
        let _g = self.lock()?;
        self.ensure_identity_locked()
    }

    /// `EnsureIdentityClearing`: removes `marker` and makes the identity in one hold of the state lock.
    pub fn ensure_identity_clearing(&self, marker: &str) -> Result<(PenIdentity, bool)> {
        let _g = self.lock()?;
        if !marker.is_empty() {
            self.remove(marker)?;
        }
        self.ensure_identity_locked()
    }

    /// `EnsureIdentityUnless`: refuses (`state: marker present`) while `marker` exists, in one hold of the state lock.
    pub fn ensure_identity_unless(&self, marker: &str) -> Result<(PenIdentity, bool)> {
        let _g = self.lock()?;
        if self.has(marker)? {
            return Err(StoreError::Refused("state: marker present".into()));
        }
        self.ensure_identity_locked()
    }

    fn ensure_identity_locked(&self) -> Result<(PenIdentity, bool)> {
        if let Some(id) = self.load_identity()? {
            return Ok((id, false));
        }
        let id = PenIdentity::generate().map_err(|e| StoreError::Refused(e.to_string()))?;
        let file = IdentityFile::of(&id);
        let val = file.to_value();
        self.write_json(IDENTITY_FILE, &val, 0o600)?;
        Ok((id, true))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zeroize_overwrites_backing_string_bytes_in_place() {
        let mut file = IdentityFile {
            sign_seed: "SIGN_SEED_BACKING_BYTES_CHECK".into(),
            noise_priv: "NOISE_PRIV_BACKING_BYTES_CHECK".into(),
        };
        let seed_len = file.sign_seed.len();
        let noise_len = file.noise_priv.len();
        file.zeroize();
        assert!(file.sign_seed.is_empty());
        assert!(file.noise_priv.is_empty());
        // Verify the still-live String allocations were actually overwritten with 0u8 (not just .clear()).
        // SAFETY: `String::zeroize` writes `0u8` via volatile writes to `0..old_len` before setting len to 0
        // while keeping the heap allocation alive.
        let seed_vec = unsafe { file.sign_seed.as_mut_vec() };
        assert!(seed_vec.capacity() >= seed_len);
        for slot in &seed_vec.spare_capacity_mut()[..seed_len] {
            assert_eq!(unsafe { slot.assume_init_read() }, 0u8);
        }
        let noise_vec = unsafe { file.noise_priv.as_mut_vec() };
        assert!(noise_vec.capacity() >= noise_len);
        for slot in &noise_vec.spare_capacity_mut()[..noise_len] {
            assert_eq!(unsafe { slot.assume_init_read() }, 0u8);
        }
    }
}
