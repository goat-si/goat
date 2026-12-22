//! Signed binary delta OTA engine and fail-closed streaming patcher (`G2DT` format).
//!
//! Provides compact binary delta generation (`diff`), fail-closed streaming patching with
//! pre-image/post-image SHA-256 verification and atomic sibling publication (`apply`),
//! and canonical deterministic signing payloads for delta manifests (`manifest`).

pub mod apply;
pub mod diff;
pub mod format;
mod fs_guard;
pub mod manifest;

#[cfg(test)]
mod tests;

pub use apply::{ApplyOptions, ApplyOutcome, apply_delta_bytes, apply_delta_file};
pub use diff::{DiffOptions, generate_delta_bytes, generate_delta_files};
pub use format::{
    CompressionKind, DELTA_FORMAT_VERSION, DELTA_HEADER_LEN, DELTA_MAGIC, DeltaHeader, OP_ADD,
    OP_COPY, OP_INSERT,
};
pub use fs_guard::{hash_regular_file, regular_dir_exists};
pub use manifest::{
    DELTA_DESCRIPTOR_DOMAIN, DELTA_MANIFEST_DOMAIN, DeltaDescriptor, MAX_MANIFEST_DELTAS,
    SignedDeltaManifest, decode_ed25519_public_key, decode_ed25519_signature,
    select_delta_for_installed_base, verify_ed25519_any, verify_ed25519_bytes,
};

use sha2::{Digest, Sha256};

/// Hard resource caps enforced before and during delta generation and streaming patch application.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeltaLimits {
    /// Maximum allowed base artifact size in bytes.
    pub max_base_bytes: u64,
    /// Maximum allowed reconstructed target artifact size in bytes.
    pub max_output_bytes: u64,
    /// Maximum allowed encoded patch file size in bytes.
    pub max_patch_bytes: u64,
    /// Maximum allowed decompressed op-stream size in bytes (decompression bomb defense).
    pub max_decompressed_bytes: u64,
    /// Maximum allowed op count in a single patch.
    pub max_ops: u64,
}

impl Default for DeltaLimits {
    fn default() -> Self {
        const MIB: u64 = 1024 * 1024;
        Self {
            max_base_bytes: 512 * MIB,
            max_output_bytes: 512 * MIB,
            max_patch_bytes: 256 * MIB,
            max_decompressed_bytes: 528 * MIB,
            max_ops: 1_000_000,
        }
    }
}

/// Summary metrics emitted when generating a binary delta patch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeltaStats {
    pub base_size: u64,
    pub target_size: u64,
    pub patch_size: u64,
    pub op_count: u64,
    pub copy_ops: u64,
    pub add_ops: u64,
    pub insert_ops: u64,
}

impl DeltaStats {
    /// Fractional size reduction relative to `target_size` (`0.90` means 90% smaller than full).
    pub fn reduction_ratio(&self) -> f64 {
        if self.target_size == 0 {
            return 0.0;
        }
        1.0 - (self.patch_size as f64 / self.target_size as f64)
    }
}

/// Fail-closed error taxonomy for binary delta OTA operations.
///
/// Errors are strictly partitioned by [`DeltaError::should_fallback_to_full`]:
/// cryptographic, policy, SSRF, and unsafe-path failures return `false` (hard reject),
/// whereas recoverable delta incompatibilities or patch corruptions return `true` so callers
/// can cleanly fall back to downloading the full signed installer.
#[derive(Debug, thiserror::Error)]
pub enum DeltaError {
    /// Installed base artifact size or SHA-256 did not match the patch pre-image.
    #[error(
        "base artifact mismatch (expected {expected_size}B sha256={expected_sha256}, actual {actual_size}B sha256={actual_sha256})"
    )]
    BaseMismatch {
        expected_size: u64,
        actual_size: u64,
        expected_sha256: String,
        actual_sha256: String,
    },
    /// Reconstructed target size or SHA-256 did not match the expected post-image.
    #[error(
        "reconstructed target mismatch (expected {expected_size}B sha256={expected_sha256}, actual {actual_size}B sha256={actual_sha256})"
    )]
    TargetMismatch {
        expected_size: u64,
        actual_size: u64,
        expected_sha256: String,
        actual_sha256: String,
    },
    /// Patch file digest did not match the pinned signed descriptor digest.
    #[error("patch digest mismatch (expected {expected_sha256}, actual {actual_sha256})")]
    PatchDigestMismatch {
        expected_sha256: String,
        actual_sha256: String,
    },
    /// No signed delta descriptor matched the installed base version and digest.
    #[error("no signed delta descriptor matches installed base")]
    NoMatchingDelta,
    /// Patch header declares an unsupported binary delta format version.
    #[error("unsupported delta format version: {0}")]
    UnsupportedVersion(u16),
    /// Patch header, framing, varint, decompression, or op stream is malformed or out of bounds.
    #[error("corrupt delta patch: {0}")]
    CorruptPatch(String),
    /// Patch or artifact exceeded configured hard resource limits.
    #[error("delta resource limit exceeded: {0}")]
    LimitExceeded(String),
    /// Delta descriptor or manifest schema validation failed.
    #[error("invalid delta descriptor: {0}")]
    InvalidDescriptor(String),
    /// Cryptographic Ed25519 signature verification failed.
    #[error("delta signature verification failed: {0}")]
    SignatureInvalid(String),
    /// Post-quantum ML-DSA-65 signature or policy check failed.
    #[error("delta post-quantum policy violation: {0}")]
    PqPolicyViolation(String),
    /// Descriptor URL failed scheme, credential, or origin-policy checks.
    #[error("disallowed delta URL: {0}")]
    DisallowedUrl(String),
    /// Release target violated channel or anti-downgrade policy.
    #[error("delta update target rejected by policy: {0}")]
    TargetPolicyRejected(String),
    /// Symlink, reparse point, FIFO, or non-regular file path was refused.
    #[error("unsafe filesystem path refused: {0}")]
    UnsafePath(String),
    /// Underlying filesystem or stream I/O error.
    #[error("delta I/O error: {0}")]
    Io(#[from] std::io::Error),
}

impl DeltaError {
    /// Returns `true` ONLY when the caller may safely fall back to downloading the full signed
    /// installer. Security, signature, PQ-policy, SSRF, rollback, and unsafe-path failures
    /// always return `false` (hard fail-closed).
    pub fn should_fallback_to_full(&self) -> bool {
        match self {
            Self::BaseMismatch { .. }
            | Self::TargetMismatch { .. }
            | Self::PatchDigestMismatch { .. }
            | Self::NoMatchingDelta
            | Self::UnsupportedVersion(_)
            | Self::CorruptPatch(_)
            | Self::LimitExceeded(_)
            | Self::Io(_) => true,
            Self::InvalidDescriptor(_)
            | Self::SignatureInvalid(_)
            | Self::PqPolicyViolation(_)
            | Self::DisallowedUrl(_)
            | Self::TargetPolicyRejected(_)
            | Self::UnsafePath(_) => false,
        }
    }
}

/// Computes the SHA-256 digest of an in-memory byte slice.
pub fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hasher.finalize().into()
}

/// Encodes a 32-byte SHA-256 digest as 64 lowercase ASCII hexadecimal characters.
pub fn encode_sha256_hex(digest: &[u8; 32]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(64);
    for &byte in digest {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

/// Decodes a strictly canonical 64-character lowercase ASCII hexadecimal SHA-256 digest.
pub fn decode_sha256_hex(raw: &str) -> Result<[u8; 32], DeltaError> {
    if raw.len() != 64 {
        return Err(DeltaError::InvalidDescriptor(
            "SHA-256 digest must be 64 lowercase hex characters".into(),
        ));
    }
    let bytes = raw.as_bytes();
    let mut out = [0u8; 32];
    for (idx, pair) in bytes.chunks_exact(2).enumerate() {
        let hi = decode_lower_hex_nibble(pair[0])?;
        let lo = decode_lower_hex_nibble(pair[1])?;
        out[idx] = (hi << 4) | lo;
    }
    Ok(out)
}

fn decode_lower_hex_nibble(b: u8) -> Result<u8, DeltaError> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        _ => Err(DeltaError::InvalidDescriptor(
            "SHA-256 digest must use lowercase hexadecimal characters only".into(),
        )),
    }
}
