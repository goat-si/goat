//! A node's identity from `identity.json`'s `{signSeed, noisePriv}` through `identity::PenIdentity::from_seeds` (never the
//! phone seed rule).
//!
//! Owner: lane P1-A (proto). Ports: `pen/internal/state/state.go:232-301` (`ReadJSON`, `identityFile`, `LoadIdentity`),
//! `pen/internal/ident/ident.go:51-66` (`FromSeeds`).
//!
//! Go reads the file with `encoding/json` (member names matched exactly, then case-insensitively; the last of repeated
//! members wins; unknown members ignored; `null` leaves a member empty) and decodes both members with base64url without
//! padding, non-strict (CR and LF are skipped, non-zero trailing bits are accepted). An empty or short key then fails
//! `FromSeeds`. The file itself, its lock and its 0600 mode belong to `goat2-pen-store` (lane P1-B).

use base64::Engine as _;
use base64::alphabet::URL_SAFE;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use serde::Serialize;
use zeroize::Zeroizing;

use crate::control::gojson::{self, Value};
use crate::identity::{IdentityError, PenIdentity, encode_b64url};

/// The file in a state directory (`state.go:283`).
pub const FILE: &str = "identity.json";

/// Why `identity.json` gave no identity. The texts are Go's where Go's are fixed strings.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum IdentityFileError {
    /// `json.Unmarshal` failed (Go wraps its own message as `state: identity.json: <err>`; the JSON error text itself is
    /// not reproduced).
    #[error("state: identity.json: invalid JSON")]
    Json,
    /// A member is not base64url (`state.go:291-294`).
    #[error("state: identity.json is corrupt")]
    Corrupt,
    /// A key is not 32 bytes (`ident.go:53-55`).
    #[error("ident: bad key length")]
    BadKeyLength,
    /// The facade refused the keys (it does not today: X25519 accepts every 32-byte private key).
    #[error("{0}")]
    Identity(IdentityError),
}

/// The file's members in Go's field order (`state.go:276-279`), as `json.Marshal` writes them. Both are private keys:
/// `Debug` redacts them and dropping the value wipes them.
#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct IdentityFile {
    #[serde(rename = "signSeed")]
    pub sign_seed: String,
    #[serde(rename = "noisePriv")]
    pub noise_priv: String,
}

impl std::fmt::Debug for IdentityFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IdentityFile")
            .field("sign_seed", &"<redacted>")
            .field("noise_priv", &"<redacted>")
            .finish()
    }
}

impl Drop for IdentityFile {
    fn drop(&mut self) {
        use zeroize::Zeroize as _;
        self.sign_seed.zeroize();
        self.noise_priv.zeroize();
    }
}

impl IdentityFile {
    /// The file form of an identity: unpadded base64url of the Ed25519 seed and the X25519 private key.
    pub fn from_identity(id: &PenIdentity) -> Self {
        Self {
            sign_seed: encode_b64url(id.sign_seed()),
            noise_priv: encode_b64url(id.noise_priv()),
        }
    }
}

/// `LoadIdentity` on the file's bytes (`state.go:282-301`).
pub fn decode(bytes: &[u8]) -> Result<PenIdentity, IdentityFileError> {
    let (sign_seed, noise_priv) = members(bytes)?;
    let seed = go_raw_url_decode(&sign_seed).ok_or(IdentityFileError::Corrupt)?;
    let noise = go_raw_url_decode(&noise_priv).ok_or(IdentityFileError::Corrupt)?;
    if seed.len() != 32 || noise.len() != 32 {
        return Err(IdentityFileError::BadKeyLength);
    }
    let mut seed32 = Zeroizing::new([0u8; 32]);
    let mut noise32 = Zeroizing::new([0u8; 32]);
    seed32.copy_from_slice(&seed);
    noise32.copy_from_slice(&noise);
    // from_seeds takes the keys by value (the frozen facade API); its own copies are wiped by PenIdentity.
    PenIdentity::from_seeds(*seed32, *noise32).map_err(IdentityFileError::Identity)
}

/// The two string members as `json.Unmarshal` into `identityFile` leaves them.
fn members(bytes: &[u8]) -> Result<(Zeroizing<String>, Zeroizing<String>), IdentityFileError> {
    let mut value = gojson::parse(bytes).map_err(|_| IdentityFileError::Json)?;
    let result = read_members(&value);
    // The parsed tree holds the key text too: wipe every top-level string before it is dropped.
    if let Value::Object(entries) = &mut value {
        for (_, member) in entries.iter_mut() {
            if let Value::String(text) = member {
                zeroize::Zeroize::zeroize(text);
            }
        }
    }
    result
}

fn read_members(
    value: &Value,
) -> Result<(Zeroizing<String>, Zeroizing<String>), IdentityFileError> {
    let mut sign_seed = Zeroizing::new(String::new());
    let mut noise_priv = Zeroizing::new(String::new());
    let entries = match value {
        Value::Null => return Ok((sign_seed, noise_priv)),
        Value::Object(entries) => entries,
        _ => return Err(IdentityFileError::Json),
    };
    let mut type_error = false;
    for (key, member) in entries {
        // Exact names first, then Go's case folding; there are only two fields and they never fold together.
        let slot = if key == "signSeed"
            || (key != "noisePriv" && gojson::field_matches(key, "signSeed"))
        {
            &mut sign_seed
        } else if gojson::field_matches(key, "noisePriv") {
            &mut noise_priv
        } else {
            continue;
        };
        match member {
            Value::String(text) => *slot = Zeroizing::new(text.clone()),
            Value::Null => {}
            // Go keeps decoding after a type error and then returns it; the load fails either way.
            _ => type_error = true,
        }
    }
    if type_error {
        return Err(IdentityFileError::Json);
    }
    Ok((sign_seed, noise_priv))
}

/// `base64.RawURLEncoding.DecodeString` (non-strict): CR and LF are ignored anywhere, padding is refused, and non-zero
/// trailing bits are accepted. The output goes straight into wiped storage sized for the input, so neither a full nor a
/// partial decode leaves a plain copy.
fn go_raw_url_decode(text: &str) -> Option<Zeroizing<Vec<u8>>> {
    const ENGINE: GeneralPurpose = GeneralPurpose::new(
        &URL_SAFE,
        GeneralPurposeConfig::new()
            .with_decode_padding_mode(DecodePaddingMode::RequireNone)
            .with_decode_allow_trailing_bits(true),
    );
    let mut cleaned: Zeroizing<Vec<u8>> = Zeroizing::new(Vec::with_capacity(text.len()));
    cleaned.extend(text.bytes().filter(|b| *b != b'\r' && *b != b'\n'));
    let mut out = Zeroizing::new(vec![0u8; cleaned.len() / 4 * 3 + 3]);
    let n = ENGINE
        .decode_slice(cleaned.as_slice(), out.as_mut_slice())
        .ok()?;
    out.truncate(n);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEED: &str = "AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE";
    const NOISE: &str = "AgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgI";
    const NODE: &str = "gr2q7gf5lh6pzfdnurnkvputhm";

    fn node_id(json: &str) -> Result<String, IdentityFileError> {
        decode(json.as_bytes()).map(|id| id.node_id())
    }

    #[test]
    fn go_decoding_rules() {
        assert_eq!(
            node_id(&format!(r#"{{"signSeed":"{SEED}","noisePriv":"{NOISE}"}}"#)).as_deref(),
            Ok(NODE)
        );
        // Case folding, unknown members, last repeated member wins, null leaves a member as it was.
        assert_eq!(
            node_id(&format!(r#"{{"SIGNSEED":"x","signseed":"{SEED}","x":1,"NoisePriv":"{NOISE}","noisePriv":null}}"#))
                .as_deref(),
            Ok(NODE)
        );
        // CR/LF inside the base64 are skipped; non-zero trailing bits are accepted (the last char 'F' instead of 'E').
        // JSON escapes \r\n (a raw CR or LF inside a string is invalid JSON, for Go too).
        let wrapped = format!("{}\\r\\n{}", &SEED[..20], &SEED[20..]);
        let loose = format!("{}F", &SEED[..42]);
        assert_eq!(
            node_id(&format!(
                r#"{{"signSeed":"{wrapped}","noisePriv":"{NOISE}"}}"#
            ))
            .as_deref(),
            Ok(NODE)
        );
        assert!(
            node_id(&format!(
                r#"{{"signSeed":"{loose}","noisePriv":"{NOISE}"}}"#
            ))
            .is_ok()
        );
    }

    #[test]
    fn go_failures() {
        assert_eq!(node_id("null"), Err(IdentityFileError::BadKeyLength));
        assert_eq!(node_id("{}"), Err(IdentityFileError::BadKeyLength));
        assert_eq!(node_id("[]"), Err(IdentityFileError::Json));
        assert_eq!(node_id("{"), Err(IdentityFileError::Json));
        assert_eq!(node_id(r#"{"signSeed":1}"#), Err(IdentityFileError::Json));
        assert_eq!(
            node_id(&format!(
                r#"{{"signSeed":"{SEED}=","noisePriv":"{NOISE}"}}"#
            )),
            Err(IdentityFileError::Corrupt)
        );
        assert_eq!(
            node_id(&format!(
                r#"{{"signSeed":"{SEED}","noisePriv":"{}"}}"#,
                &NOISE[..40]
            )),
            Err(IdentityFileError::BadKeyLength)
        );
    }

    #[test]
    fn debug_never_prints_the_keys() {
        let id =
            decode(format!(r#"{{"signSeed":"{SEED}","noisePriv":"{NOISE}"}}"#).as_bytes()).unwrap();
        let shown = format!("{:?}", IdentityFile::from_identity(&id));
        assert_eq!(
            shown,
            r#"IdentityFile { sign_seed: "<redacted>", noise_priv: "<redacted>" }"#
        );
    }

    #[test]
    fn file_form_round_trips() {
        let id =
            decode(format!(r#"{{"signSeed":"{SEED}","noisePriv":"{NOISE}"}}"#).as_bytes()).unwrap();
        let file = IdentityFile::from_identity(&id);
        assert_eq!(
            serde_json::to_string(&file).unwrap(),
            format!(r#"{{"signSeed":"{SEED}","noisePriv":"{NOISE}"}}"#)
        );
    }
}
