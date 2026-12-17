//! The one machine a bound invite admits (`pen/internal/mesh/bound.go`: `Subject`, `ValidMintID`).

use super::b64;
use super::record::{CardBody, MeshError, fail};
use crate::identity;
use crate::strictjson::{self, Fields, Value};

/// A bound invite's subject: its card must carry exactly these keys and this name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Subject {
    pub sign_pub: String,
    pub noise_pub: String,
    pub name: String,
}

const NAMES: &[&str] = &["signPub", "noisePub", "name"];

impl Subject {
    /// `Subject.UnmarshalJSON`: exactly the three members, so a misspelled one is refused.
    pub fn from_value(v: &Value) -> Result<Self, MeshError> {
        let bytes = strictjson::encode(v);
        let obj = strictjson::unmarshal_exact(&bytes, NAMES)?;
        let f = Fields::of(&obj, NAMES)?;
        Ok(Subject {
            sign_pub: f.string("signPub")?,
            noise_pub: f.string("noisePub")?,
            name: f.string("name")?,
        })
    }

    /// `Subject`'s JSON.
    pub fn to_value(&self) -> Value {
        Value::Object(vec![
            ("signPub".into(), Value::str(&self.sign_pub)),
            ("noisePub".into(), Value::str(&self.noise_pub)),
            ("name".into(), Value::str(&self.name)),
        ])
    }

    /// `Subject.Valid`: both keys canonical base64url 32-byte keys, and a valid node name.
    pub fn valid(&self) -> Result<(), MeshError> {
        for k in [&self.sign_pub, &self.noise_pub] {
            if b64::decode_key(k).is_none_or(|b| b64::encode(&b) != *k) {
                return fail("subject keys must be canonical base64url 32-byte keys");
            }
        }
        if !identity::valid_node_name(&self.name) {
            return fail("subject name is not a valid node name");
        }
        Ok(())
    }

    /// `admits`: a card carrying the subject's keys, spelled exactly, and its name.
    pub fn admits(&self, cb: &CardBody) -> bool {
        cb.sign_pub == self.sign_pub && cb.noise_pub == self.noise_pub && cb.name == self.name
    }

    /// `AdmitsNoise`.
    pub fn admits_noise(&self, noise: &[u8]) -> bool {
        self.noise_pub == b64::encode(noise)
    }
}

/// `ValidMintID`: 1 to 64 ASCII letters, digits, `-`, `_`, `.` or `:`.
pub fn valid_mint_id(m: &str) -> bool {
    (1..=64).contains(&m.len())
        && m.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.:".contains(&c))
}
