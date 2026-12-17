//! `identity.json`: `{signSeed, noisePriv}` (lenient base64url, as Go's `ident.B64` reads them), and the node identity
//! made from it with `from_seeds` (never the phone's seed rule).
//!
//! Owner: lane P1-B (store + mesh). Ports: `pen/internal/state/state.go` (`LoadIdentity`, `EnsureIdentity*`).

use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::mesh::b64;
use goat2_pen_proto::strictjson::{Fields, Value};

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

const NAMES: &[&str] = &["signSeed", "noisePriv"];

impl IdentityFile {
    /// Go's `json.Unmarshal` into `identityFile`.
    pub fn from_value(v: &Value) -> Result<Self> {
        let f = Fields::of(v, NAMES).map_err(|e| StoreError::json(IDENTITY_FILE, e))?;
        let g = |n| f.string(n).map_err(|e| StoreError::json(IDENTITY_FILE, e));
        Ok(IdentityFile {
            sign_seed: g("signSeed")?,
            noise_priv: g("noisePriv")?,
        })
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
        let (Some(seed), Some(np)) = (b64::decode(&self.sign_seed), b64::decode(&self.noise_priv))
        else {
            return Err(StoreError::Refused(
                "state: identity.json is corrupt".into(),
            ));
        };
        let (Ok(seed), Ok(np)) = (<[u8; 32]>::try_from(seed), <[u8; 32]>::try_from(np)) else {
            return Err(StoreError::Refused("ident: bad key length".into()));
        };
        PenIdentity::from_seeds(seed, np).map_err(|e| StoreError::Refused(e.to_string()))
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
        self.write_json(IDENTITY_FILE, &IdentityFile::of(&id).to_value(), 0o600)?;
        Ok((id, true))
    }
}
