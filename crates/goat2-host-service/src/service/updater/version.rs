//! Strict semver ordering and the manifest field checks.

use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum PrereleaseIdent {
    Numeric(u64),
    AlphaNumeric(String),
}

impl Ord for PrereleaseIdent {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        use std::cmp::Ordering;
        match (self, other) {
            (Self::Numeric(a), Self::Numeric(b)) => a.cmp(b),
            (Self::Numeric(_), Self::AlphaNumeric(_)) => Ordering::Less,
            (Self::AlphaNumeric(_), Self::Numeric(_)) => Ordering::Greater,
            (Self::AlphaNumeric(a), Self::AlphaNumeric(b)) => a.cmp(b),
        }
    }
}

impl PartialOrd for PrereleaseIdent {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// Strict SemVer 2.0 release version (`MAJOR.MINOR.PATCH[-prerelease][+build]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SemVer {
    major: u64,
    minor: u64,
    patch: u64,
    prerelease: Vec<PrereleaseIdent>,
}

impl SemVer {
    pub(super) fn parse(raw: &str) -> Result<Self, UpdaterError> {
        // Strip build metadata (+...) which does not affect precedence per SemVer 2.0.
        let without_build = match raw.split_once('+') {
            Some((head, build)) => {
                if build.is_empty()
                    || build.split('.').any(|seg| {
                        seg.is_empty()
                            || !seg.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    })
                {
                    return Err(UpdaterError::InvalidManifest {
                        field: "version",
                        reason: "invalid SemVer build metadata",
                    });
                }
                head
            }
            None => raw,
        };

        let (core, pre_opt) = match without_build.split_once('-') {
            Some((c, pre)) => (c, Some(pre)),
            None => (without_build, None),
        };

        let mut parts = core.split('.');
        let parse_num = |seg: Option<&str>| -> Result<u64, UpdaterError> {
            let s = seg.ok_or(UpdaterError::InvalidManifest {
                field: "version",
                reason: "expected MAJOR.MINOR.PATCH SemVer format",
            })?;
            if s.is_empty()
                || (s.len() > 1 && s.starts_with('0'))
                || !s.bytes().all(|b| b.is_ascii_digit())
            {
                return Err(UpdaterError::InvalidManifest {
                    field: "version",
                    reason: "invalid SemVer numeric component",
                });
            }
            s.parse::<u64>().map_err(|_| UpdaterError::InvalidManifest {
                field: "version",
                reason: "SemVer numeric component overflow",
            })
        };

        let major = parse_num(parts.next())?;
        let minor = parse_num(parts.next())?;
        let patch = parse_num(parts.next())?;
        if parts.next().is_some() {
            return Err(UpdaterError::InvalidManifest {
                field: "version",
                reason: "expected exactly three MAJOR.MINOR.PATCH components",
            });
        }

        let mut prerelease = Vec::new();
        if let Some(pre) = pre_opt {
            if pre.is_empty() {
                return Err(UpdaterError::InvalidManifest {
                    field: "version",
                    reason: "empty SemVer prerelease section",
                });
            }
            for seg in pre.split('.') {
                if seg.is_empty() || !seg.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
                    return Err(UpdaterError::InvalidManifest {
                        field: "version",
                        reason: "invalid SemVer prerelease identifier",
                    });
                }
                if seg.bytes().all(|b| b.is_ascii_digit()) {
                    if seg.len() > 1 && seg.starts_with('0') {
                        return Err(UpdaterError::InvalidManifest {
                            field: "version",
                            reason: "numeric SemVer prerelease identifier has leading zero",
                        });
                    }
                    let num = seg
                        .parse::<u64>()
                        .map_err(|_| UpdaterError::InvalidManifest {
                            field: "version",
                            reason: "SemVer prerelease numeric overflow",
                        })?;
                    prerelease.push(PrereleaseIdent::Numeric(num));
                } else {
                    prerelease.push(PrereleaseIdent::AlphaNumeric(seg.to_owned()));
                }
            }
        }

        Ok(Self {
            major,
            minor,
            patch,
            prerelease,
        })
    }
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        use std::cmp::Ordering;
        match (self.major, self.minor, self.patch).cmp(&(other.major, other.minor, other.patch)) {
            Ordering::Equal => match (self.prerelease.is_empty(), other.prerelease.is_empty()) {
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => self.prerelease.cmp(&other.prerelease),
            },
            ord => ord,
        }
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// Verify that `candidate_version` is strictly newer than `current_version` per SemVer 2.0.
pub fn ensure_strict_upgrade(
    current_version: &str,
    candidate_version: &str,
) -> Result<(), UpdaterError> {
    validate_version(current_version)?;
    validate_version(candidate_version)?;
    let current = SemVer::parse(current_version)?;
    let candidate = SemVer::parse(candidate_version)?;
    if candidate <= current {
        return Err(UpdaterError::DowngradeOrReplayRejected {
            current: current_version.to_owned(),
            candidate: candidate_version.to_owned(),
        });
    }
    Ok(())
}

pub(super) fn validate_version(version: &str) -> Result<(), UpdaterError> {
    if version.is_empty()
        || version.len() > 128
        || version.contains("..")
        || version.contains('/')
        || version.contains('\\')
    {
        return Err(UpdaterError::InvalidManifest {
            field: "version",
            reason: "must be non-empty safe ASCII without path separators or `..`",
        });
    }
    let bytes = version.as_bytes();
    if !bytes[0].is_ascii_alphanumeric()
        || !bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+' | b'_'))
    {
        return Err(UpdaterError::InvalidManifest {
            field: "version",
            reason: "contains disallowed characters",
        });
    }
    Ok(())
}

pub(super) fn validate_target_triple(triple: &str) -> Result<(), UpdaterError> {
    if triple.is_empty()
        || triple.len() > 128
        || triple.contains("..")
        || triple.contains('/')
        || triple.contains('\\')
    {
        return Err(UpdaterError::InvalidManifest {
            field: "target_triple",
            reason: "must be non-empty safe ASCII",
        });
    }
    if !triple
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err(UpdaterError::InvalidManifest {
            field: "target_triple",
            reason: "contains disallowed characters",
        });
    }
    Ok(())
}

pub(super) fn validate_key_id(key_id: &str) -> Result<(), UpdaterError> {
    if key_id.is_empty() || key_id.len() > 128 {
        return Err(UpdaterError::InvalidManifest {
            field: "key_id",
            reason: "must be 1..=128 safe ASCII characters",
        });
    }
    if !key_id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
    {
        return Err(UpdaterError::InvalidManifest {
            field: "key_id",
            reason: "contains disallowed characters",
        });
    }
    Ok(())
}

pub(super) fn parse_lowercase_sha256_hex(hex: &str) -> Result<[u8; 32], UpdaterError> {
    if hex.len() != 64
        || !hex
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(UpdaterError::InvalidManifest {
            field: "sha256",
            reason: "must be 64 lowercase hexadecimal characters",
        });
    }
    decode_hex_fixed::<32>(hex).ok_or(UpdaterError::InvalidManifest {
        field: "sha256",
        reason: "invalid hex encoding",
    })
}

pub(super) fn decode_ed25519_signature(
    encoded: &str,
) -> Result<[u8; ED25519_SIGNATURE_LEN], UpdaterError> {
    if encoded.is_empty() || encoded.len() > 256 || !encoded.is_ascii() {
        return Err(UpdaterError::MalformedSignature);
    }
    if encoded.len() == ED25519_SIGNATURE_LEN * 2
        && encoded.bytes().all(|b| b.is_ascii_hexdigit())
        && let Some(bytes) = decode_hex_fixed::<ED25519_SIGNATURE_LEN>(encoded)
    {
        return Ok(bytes);
    }
    for engine in [&STANDARD, &STANDARD_NO_PAD, &URL_SAFE, &URL_SAFE_NO_PAD] {
        if let Ok(decoded) = engine.decode(encoded)
            && decoded.len() == ED25519_SIGNATURE_LEN
        {
            let mut out = [0u8; ED25519_SIGNATURE_LEN];
            out.copy_from_slice(&decoded);
            return Ok(out);
        }
    }
    Err(UpdaterError::MalformedSignature)
}

pub(super) fn decode_hex_fixed<const N: usize>(hex: &str) -> Option<[u8; N]> {
    if hex.len() != N * 2 {
        return None;
    }
    let bytes = hex.as_bytes();
    let mut out = [0u8; N];
    for i in 0..N {
        let hi = hex_nibble(bytes[i * 2])?;
        let lo = hex_nibble(bytes[i * 2 + 1])?;
        out[i] = (hi << 4) | lo;
    }
    Some(out)
}

pub(super) fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

pub(super) fn encode_lowercase_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}
