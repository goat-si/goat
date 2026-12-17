//! `versions.json`: the goat2-pen version each member (by Noise key) last announced in a sync hello. A file that does
//! not parse reads as empty, which fails closed (no member counts as 1.1 until it announces again); a read error is an
//! error.
//!
//! Owner: lane P1-B (store + mesh). Ports: `pen/internal/daemon/versions.go`.

use goat2_pen_proto::strictjson::{self, Value};

use crate::dirs::Home;
use crate::error::Result;

/// The file name.
pub const VERSIONS_FILE: &str = "versions.json";

/// The announcements by Noise key, sorted by key (Go writes maps sorted).
pub type Versions = Vec<(String, String)>;

/// `loadVersions`'s decode: syntax or type errors give an empty map.
pub fn decode_versions(b: &[u8]) -> Versions {
    let Ok(v) = strictjson::parse(b) else {
        return Vec::new();
    };
    let Value::Object(members) = &v else {
        return Vec::new();
    };
    let mut out: Versions = Vec::new();
    for (k, val) in members {
        let s = match val {
            Value::String(s) => s.clone(),
            Value::Null => String::new(),
            _ => return Vec::new(),
        };
        match out.iter_mut().find(|(ok, _)| ok == k) {
            Some(slot) => slot.1 = s,
            None => out.push((k.clone(), s)),
        }
    }
    out.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    out
}

/// The file's JSON (keys sorted).
pub fn versions_value(v: &Versions) -> Value {
    Value::map(v.iter().map(|(k, s)| (k.clone(), Value::str(s))).collect())
}

impl Home {
    /// `loadVersions`.
    pub fn load_versions(&self) -> Result<Versions> {
        Ok(self
            .read_bytes(VERSIONS_FILE)?
            .map(|b| decode_versions(&b))
            .unwrap_or_default())
    }

    /// `saveVersions`: under the state lock.
    pub fn save_versions(&self, v: &Versions) -> Result<()> {
        let _g = self.lock()?;
        self.write_json(VERSIONS_FILE, &versions_value(v), 0o600)
    }
}
