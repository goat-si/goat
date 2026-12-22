//! Canonical deterministic signing payloads and Ed25519 verification for binary delta manifests.

use super::format::DELTA_HEADER_LEN;
use super::{DeltaError, decode_sha256_hex};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use url::Url;

/// Explicit domain prefix for standalone [`DeltaDescriptor`] signing payloads.
pub const DELTA_DESCRIPTOR_DOMAIN: &[u8] = b"goat2-delta-descriptor-v1\n";
/// Explicit domain prefix for [`SignedDeltaManifest`] envelope signing payloads.
pub const DELTA_MANIFEST_DOMAIN: &[u8] = b"goat2-release-delta-manifest-v1\n";
/// Hard upper bound on delta descriptors per manifest to prevent resource exhaustion.
pub const MAX_MANIFEST_DELTAS: usize = 64;

/// DER SubjectPublicKeyInfo header for a 32-byte Ed25519 public key (RFC 8410).
const ED25519_SPKI_PREFIX: [u8; 12] = [
    0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
];

/// Signed metadata describing a binary delta from `from_version` (`base_sha256`) to `to_version`
/// (`target_sha256`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeltaDescriptor {
    pub from_version: String,
    pub to_version: String,
    pub base_sha256: String,
    pub target_sha256: String,
    pub patch_sha256: String,
    pub patch_size: u64,
    pub target_size: u64,
    pub url: String,
}

impl DeltaDescriptor {
    /// Validates all descriptor fields strictly before signing, verifying, or applying.
    pub fn validate(&self) -> Result<(), DeltaError> {
        validate_version_field(&self.from_version, "fromVersion")?;
        validate_version_field(&self.to_version, "toVersion")?;
        if self.from_version == self.to_version {
            return Err(DeltaError::InvalidDescriptor(
                "fromVersion and toVersion must differ".into(),
            ));
        }
        decode_sha256_hex(&self.base_sha256)?;
        decode_sha256_hex(&self.target_sha256)?;
        decode_sha256_hex(&self.patch_sha256)?;
        if self.patch_size < DELTA_HEADER_LEN as u64 {
            return Err(DeltaError::InvalidDescriptor(format!(
                "patchSize {} is smaller than minimum header length {DELTA_HEADER_LEN}",
                self.patch_size
            )));
        }
        validate_delta_url(&self.url)?;
        Ok(())
    }

    /// Returns the deterministic, domain-separated canonical signing bytes for this descriptor.
    ///
    /// Uses an explicit [`BTreeMap`] so JSON keys are always emitted in lexicographical order
    /// regardless of workspace `serde_json` feature flags.
    pub fn canonical_signing_payload(&self) -> Result<Vec<u8>, DeltaError> {
        self.validate()?;
        let json = serde_json::to_vec(&self.to_canonical_map()).map_err(|err| {
            DeltaError::InvalidDescriptor(format!("failed to serialize descriptor: {err}"))
        })?;
        let mut out = Vec::with_capacity(DELTA_DESCRIPTOR_DOMAIN.len() + json.len());
        out.extend_from_slice(DELTA_DESCRIPTOR_DOMAIN);
        out.extend_from_slice(&json);
        Ok(out)
    }

    fn to_canonical_map(&self) -> BTreeMap<&'static str, serde_json::Value> {
        let mut map = BTreeMap::new();
        map.insert(
            "baseSha256",
            serde_json::Value::from(self.base_sha256.as_str()),
        );
        map.insert(
            "fromVersion",
            serde_json::Value::from(self.from_version.as_str()),
        );
        map.insert(
            "patchSha256",
            serde_json::Value::from(self.patch_sha256.as_str()),
        );
        map.insert("patchSize", serde_json::Value::from(self.patch_size));
        map.insert(
            "targetSha256",
            serde_json::Value::from(self.target_sha256.as_str()),
        );
        map.insert("targetSize", serde_json::Value::from(self.target_size));
        map.insert(
            "toVersion",
            serde_json::Value::from(self.to_version.as_str()),
        );
        map.insert("url", serde_json::Value::from(self.url.as_str()));
        map
    }
}

/// Signed release delta manifest publishing one or more delta paths targeting `to_version`.
///
/// Both Ed25519 (`ed25519Signature`) and optional FIPS 204 ML-DSA-65 (`mldsa65Signature`) sign
/// the exact same [`SignedDeltaManifest::canonical_signing_payload`] bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SignedDeltaManifest {
    pub schema_version: u32,
    pub to_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub serial: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
    pub deltas: Vec<DeltaDescriptor>,
    pub ed25519_signature: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mldsa65_signature: Option<String>,
}

impl SignedDeltaManifest {
    /// Validates envelope invariants, bounds, descriptor consistency, and base uniqueness.
    pub fn validate(&self) -> Result<(), DeltaError> {
        if self.schema_version != 1 {
            return Err(DeltaError::InvalidDescriptor(format!(
                "unsupported delta manifest schemaVersion: {}",
                self.schema_version
            )));
        }
        validate_version_field(&self.to_version, "toVersion")?;
        if let Some(serial) = self.serial
            && serial == 0
        {
            return Err(DeltaError::InvalidDescriptor(
                "delta manifest serial must be a positive integer".into(),
            ));
        }
        if let Some(ref channel) = self.channel
            && channel != "stable"
            && channel != "nightly"
        {
            return Err(DeltaError::InvalidDescriptor(format!(
                "invalid delta manifest channel: {channel}"
            )));
        }
        if let Some(ref platform) = self.platform
            && (platform.is_empty()
                || platform.len() > 64
                || !platform
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')))
        {
            return Err(DeltaError::InvalidDescriptor(
                "invalid delta manifest platform".into(),
            ));
        }
        if let Some(ref expires_at) = self.expires_at {
            parse_expires_at(expires_at)?;
        }
        if self.deltas.len() > MAX_MANIFEST_DELTAS {
            return Err(DeltaError::InvalidDescriptor(format!(
                "delta manifest contains {} descriptors, exceeding max {MAX_MANIFEST_DELTAS}",
                self.deltas.len()
            )));
        }
        let mut seen_bases = HashSet::with_capacity(self.deltas.len());
        for desc in &self.deltas {
            desc.validate()?;
            if desc.to_version != self.to_version {
                return Err(DeltaError::InvalidDescriptor(format!(
                    "delta descriptor toVersion {} does not match manifest toVersion {}",
                    desc.to_version, self.to_version
                )));
            }
            if !seen_bases.insert(desc.base_sha256.as_str()) {
                return Err(DeltaError::InvalidDescriptor(format!(
                    "duplicate delta descriptor for baseSha256 {}",
                    desc.base_sha256
                )));
            }
        }
        Ok(())
    }

    /// Returns the deterministic, domain-separated canonical signing bytes covering all manifest
    /// fields except `ed25519Signature` and `mldsa65Signature`.
    pub fn canonical_signing_payload(&self) -> Result<Vec<u8>, DeltaError> {
        self.validate()?;
        let json = canonical_json(&self.signed_fields())?;
        let mut out = Vec::with_capacity(DELTA_MANIFEST_DOMAIN.len() + json.len());
        out.extend_from_slice(DELTA_MANIFEST_DOMAIN);
        out.extend_from_slice(&json);
        Ok(out)
    }

    /// The published manifest: the signed fields and the signatures as one line of JSON with sorted
    /// keys, the bytes the release writes.
    pub fn to_canonical_json(&self) -> Result<Vec<u8>, DeltaError> {
        self.validate()?;
        let mut map = self.signed_fields();
        map.insert("ed25519Signature", self.ed25519_signature.as_str().into());
        if let Some(ref signature) = self.mldsa65_signature {
            map.insert("mldsa65Signature", signature.as_str().into());
        }
        canonical_json(&map)
    }

    fn signed_fields(&self) -> BTreeMap<&'static str, serde_json::Value> {
        let mut map = BTreeMap::new();
        if let Some(ref channel) = self.channel {
            map.insert("channel", serde_json::Value::from(channel.as_str()));
        }
        let deltas_val: Vec<serde_json::Value> = self
            .deltas
            .iter()
            .map(|d| {
                let obj: serde_json::Map<String, serde_json::Value> = d
                    .to_canonical_map()
                    .into_iter()
                    .map(|(k, v)| (k.to_owned(), v))
                    .collect();
                serde_json::Value::Object(obj)
            })
            .collect();
        map.insert("deltas", serde_json::Value::Array(deltas_val));
        if let Some(ref expires_at) = self.expires_at {
            map.insert("expiresAt", serde_json::Value::from(expires_at.as_str()));
        }
        if let Some(ref platform) = self.platform {
            map.insert("platform", serde_json::Value::from(platform.as_str()));
        }
        map.insert(
            "schemaVersion",
            serde_json::Value::from(self.schema_version),
        );
        if let Some(serial) = self.serial {
            map.insert("serial", serde_json::Value::from(serial));
        }
        map.insert(
            "toVersion",
            serde_json::Value::from(self.to_version.as_str()),
        );

        map
    }

    /// Verifies `ed25519_signature` over [`Self::canonical_signing_payload`] against a trusted
    /// Ed25519 public key ring.
    pub fn verify_ed25519(&self, public_keys: &[Vec<u8>]) -> Result<(), DeltaError> {
        let payload = self.canonical_signing_payload()?;
        verify_ed25519_any(&payload, self.ed25519_signature.as_bytes(), public_keys)
    }

    /// Rejects this manifest with [`DeltaError::TargetPolicyRejected`] if `expires_at` is set and
    /// less than or equal to `now_unix_millis`.
    pub fn check_not_expired_at_unix_millis(&self, now_unix_millis: i64) -> Result<(), DeltaError> {
        if let Some(ref raw) = self.expires_at {
            let expires_ms = parse_expires_at(raw)?;
            if expires_ms <= now_unix_millis {
                return Err(DeltaError::TargetPolicyRejected(format!(
                    "delta manifest expired at {raw}"
                )));
            }
        }
        Ok(())
    }
}

fn canonical_json(map: &BTreeMap<&'static str, serde_json::Value>) -> Result<Vec<u8>, DeltaError> {
    serde_json::to_vec(map).map_err(|err| {
        DeltaError::InvalidDescriptor(format!("failed to serialize delta manifest: {err}"))
    })
}

/// Returns the current UTC wall-clock time in Unix milliseconds for manifest expiry checks.
pub fn current_unix_millis() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn parse_expires_at(raw: &str) -> Result<i64, DeltaError> {
    if raw.is_empty() || raw.len() > 64 || raw.trim() != raw {
        return Err(DeltaError::InvalidDescriptor(
            "delta manifest expiresAt must be a trimmed RFC 3339 timestamp (<= 64 bytes)".into(),
        ));
    }
    chrono::DateTime::parse_from_rfc3339(raw)
        .map(|dt| dt.timestamp_millis())
        .map_err(|_| {
            DeltaError::InvalidDescriptor(format!(
                "delta manifest expiresAt is not valid RFC 3339: {raw}"
            ))
        })
}

/// Selects the matching [`DeltaDescriptor`] for the installed artifact version and lowercase
/// SHA-256 hex digest targeting `target_version`.
pub fn select_delta_for_installed_base<'a>(
    deltas: &'a [DeltaDescriptor],
    installed_version: &str,
    installed_base_sha256: &str,
    target_version: &str,
) -> Option<&'a DeltaDescriptor> {
    let normalized_sha = installed_base_sha256.trim();
    deltas.iter().find(|d| {
        d.from_version == installed_version
            && d.to_version == target_version
            && d.base_sha256 == normalized_sha
    })
}

/// Decodes an Ed25519 public key from raw 32-byte binary, 44-byte SPKI DER, strict SPKI PEM
/// (`-----BEGIN PUBLIC KEY-----` ... `-----END PUBLIC KEY-----` with no trailing text),
/// 64-char hex, or base64.
pub fn decode_ed25519_public_key(raw: &[u8]) -> Result<[u8; 32], DeltaError> {
    if let Some(pk) = extract_ed25519_pk_bytes(raw) {
        return Ok(pk);
    }
    if let Ok(text) = std::str::from_utf8(raw) {
        let trimmed = text.trim();
        if let Some(body) = trimmed
            .strip_prefix("-----BEGIN PUBLIC KEY-----")
            .and_then(|rest| rest.strip_suffix("-----END PUBLIC KEY-----"))
        {
            if let Some(der) = decode_base64_pem_body(body)
                && der.len() == 44
                && der.starts_with(&ED25519_SPKI_PREFIX)
            {
                let mut out = [0u8; 32];
                out.copy_from_slice(&der[12..44]);
                return Ok(out);
            }
            return Err(DeltaError::SignatureInvalid(
                "invalid Ed25519 SPKI PEM public key".into(),
            ));
        }
        if trimmed.len() == 64
            && let Some(bytes) = decode_hex_any_case(trimmed)
            && let Some(pk) = extract_ed25519_pk_bytes(&bytes)
        {
            return Ok(pk);
        }
        if let Some(bytes) = decode_base64_compact(trimmed)
            && let Some(pk) = extract_ed25519_pk_bytes(&bytes)
        {
            return Ok(pk);
        }
    }
    Err(DeltaError::SignatureInvalid(
        "invalid Ed25519 public key".into(),
    ))
}

/// Decodes an Ed25519 detached signature from raw 64-byte binary, 128-char hex, or base64.
pub fn decode_ed25519_signature(raw: &[u8]) -> Result<[u8; 64], DeltaError> {
    if raw.len() == 64 {
        let mut out = [0u8; 64];
        out.copy_from_slice(raw);
        return Ok(out);
    }
    if let Ok(text) = std::str::from_utf8(raw) {
        let trimmed = text.trim();
        if trimmed.len() == 128
            && let Some(bytes) = decode_hex_any_case(trimmed)
            && bytes.len() == 64
        {
            let mut out = [0u8; 64];
            out.copy_from_slice(&bytes);
            return Ok(out);
        }
        if let Some(bytes) = decode_base64_compact(trimmed)
            && bytes.len() == 64
        {
            let mut out = [0u8; 64];
            out.copy_from_slice(&bytes);
            return Ok(out);
        }
    }
    Err(DeltaError::SignatureInvalid(
        "invalid Ed25519 signature".into(),
    ))
}

/// Verifies an Ed25519 detached signature over `payload` using `ring`.
pub fn verify_ed25519_bytes(
    payload: &[u8],
    signature_raw: &[u8],
    public_key_raw: &[u8],
) -> Result<(), DeltaError> {
    let pk = decode_ed25519_public_key(public_key_raw)?;
    let sig = decode_ed25519_signature(signature_raw)?;
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, &pk)
        .verify(payload, &sig)
        .map_err(|_| DeltaError::SignatureInvalid("Ed25519 signature verification failed".into()))
}

/// Verifies an Ed25519 detached signature against a key ring: succeeds if any key verifies.
pub fn verify_ed25519_any(
    payload: &[u8],
    signature_raw: &[u8],
    public_keys: &[Vec<u8>],
) -> Result<(), DeltaError> {
    if public_keys.is_empty() {
        return Err(DeltaError::SignatureInvalid(
            "no trusted Ed25519 release public keys".into(),
        ));
    }
    let mut last_err = None;
    for key in public_keys {
        match verify_ed25519_bytes(payload, signature_raw, key) {
            Ok(()) => return Ok(()),
            Err(err) => last_err = Some(err),
        }
    }
    Err(last_err.unwrap_or_else(|| {
        DeltaError::SignatureInvalid("Ed25519 signature verification failed".into())
    }))
}

fn validate_version_field(raw: &str, field: &str) -> Result<(), DeltaError> {
    if raw.is_empty()
        || raw.len() > 128
        || raw == "."
        || raw == ".."
        || !raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'+' | b'-'))
    {
        return Err(DeltaError::InvalidDescriptor(format!(
            "invalid {field}: {raw}"
        )));
    }
    Ok(())
}

/// Validates a delta artifact URL: requires `https://` for remote hosts, permitting `http://`
/// strictly for loopback (`127.0.0.0/8`, `::1`, `localhost`). Rejects credentials, queries,
/// fragments, and unspecified addresses (`0.0.0.0`, `::`).
pub fn validate_delta_url(raw: &str) -> Result<Url, DeltaError> {
    let trimmed = raw.trim();
    if trimmed != raw || trimmed.is_empty() {
        return Err(DeltaError::DisallowedUrl(
            "delta URL must not be empty or have surrounding whitespace".into(),
        ));
    }
    let url = Url::parse(trimmed)
        .map_err(|_| DeltaError::DisallowedUrl("invalid delta URL syntax".into()))?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(DeltaError::DisallowedUrl(
            "delta URL must not contain credentials, query string, or fragment".into(),
        ));
    }
    match url.host() {
        None => {
            return Err(DeltaError::DisallowedUrl("delta URL missing host".into()));
        }
        Some(url::Host::Ipv4(ip)) if ip.is_unspecified() => {
            return Err(DeltaError::DisallowedUrl(
                "unspecified IPv4 address is forbidden in delta URL".into(),
            ));
        }
        Some(url::Host::Ipv6(ip))
            if ip.is_unspecified() || ip.to_ipv4_mapped().is_some_and(|v4| v4.is_unspecified()) =>
        {
            return Err(DeltaError::DisallowedUrl(
                "unspecified IPv6 address is forbidden in delta URL".into(),
            ));
        }
        _ => {}
    }
    match url.scheme() {
        "https" => Ok(url),
        "http" => {
            let is_loopback = match url.host() {
                Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
                Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
                Some(url::Host::Domain(domain)) => domain.eq_ignore_ascii_case("localhost"),
                None => false,
            };
            if is_loopback {
                Ok(url)
            } else {
                Err(DeltaError::DisallowedUrl(
                    "non-loopback http:// delta URLs are forbidden; use https://".into(),
                ))
            }
        }
        _ => Err(DeltaError::DisallowedUrl(
            "delta URL scheme must be https://".into(),
        )),
    }
}

fn extract_ed25519_pk_bytes(bytes: &[u8]) -> Option<[u8; 32]> {
    if bytes.len() == 32 {
        let mut out = [0u8; 32];
        out.copy_from_slice(bytes);
        return Some(out);
    }
    if bytes.len() == 44 && bytes.starts_with(&ED25519_SPKI_PREFIX) {
        let mut out = [0u8; 32];
        out.copy_from_slice(&bytes[12..44]);
        return Some(out);
    }
    None
}

fn decode_base64_pem_body(body: &str) -> Option<Vec<u8>> {
    let mut compact = String::with_capacity(body.len());
    for line in body.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if !line
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
        {
            return None;
        }
        compact.push_str(line);
    }
    if compact.is_empty() {
        return None;
    }
    base64::engine::general_purpose::STANDARD
        .decode(&compact)
        .ok()
}

fn decode_base64_compact(raw: &str) -> Option<Vec<u8>> {
    let compact: String = raw.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    if compact.is_empty() {
        return None;
    }
    base64::engine::general_purpose::STANDARD
        .decode(&compact)
        .ok()
        .or_else(|| {
            base64::engine::general_purpose::STANDARD_NO_PAD
                .decode(&compact)
                .ok()
        })
}

fn decode_hex_any_case(raw: &str) -> Option<Vec<u8>> {
    if raw.is_empty() || !raw.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(raw.len() / 2);
    for pair in raw.as_bytes().chunks_exact(2) {
        let hi = (pair[0] as char).to_digit(16)?;
        let lo = (pair[1] as char).to_digit(16)?;
        out.push(((hi << 4) | lo) as u8);
    }
    Some(out)
}
