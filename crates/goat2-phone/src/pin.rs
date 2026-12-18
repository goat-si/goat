//! SHA-256 release pin for the standalone `agent-iphone` sidecar binary published to
//! `https://github.com/goat-si/agent-iphone-releases`.
//!
//! Pinned to release tag `v0.1.0-alpha.18`; the binary reports `agent-iphone 0.1.0` from `--version`.
//! [`crate::provision`] still fails closed whenever any archive descriptor carries `sha256: None`
//! and never downloads or executes unverified bytes.

/// Public GitHub repository hosting prebuilt `agent-iphone` sidecar release archives.
pub const RELEASES_REPO: &str = "goat-si/agent-iphone-releases";

/// Strictly HTTPS release asset base URL for [`RELEASES_REPO`].
pub const RELEASE_DOWNLOAD_BASE_URL: &str =
    "https://github.com/goat-si/agent-iphone-releases/releases/download";

/// Pinned `agent-iphone` sidecar version exactly as `agent-iphone --version` reports it.
/// The pre-release suffix lives only in [`RELEASE_TAG`] and the asset names; the verified cache
/// manifest still pins the exact archive name and SHA-256.
pub const SIDECAR_VERSION: &str = "0.1.0";

/// Release tag corresponding to [`SIDECAR_VERSION`].
pub const RELEASE_TAG: &str = "v0.1.0-alpha.18";

/// One release asset descriptor and its optional pinned lowercase SHA-256 hex digest.
///
/// When `sha256` is `None`, auto-install and verified cache resolution fail closed so
/// unverified bytes are never downloaded or executed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArchiveDescriptor {
    pub name: &'static str,
    pub sha256: Option<&'static str>,
}

pub const DARWIN_ARM64: ArchiveDescriptor = ArchiveDescriptor {
    name: "agent-iphone-v0.1.0-alpha.18-darwin-arm64.tar.gz",
    sha256: Some("032e497dd0071bc3e2cb9049dedb9f3254d7ab24ffbb7a3003370537669409aa"),
};

pub const LINUX_X86_64: ArchiveDescriptor = ArchiveDescriptor {
    name: "agent-iphone-v0.1.0-alpha.18-linux-x86_64.tar.gz",
    sha256: Some("3e9e1b68cc8b2526ccb610f38d65f3061a39f7e505ec6bb26f8274d5f539de77"),
};

pub const LINUX_ARM64: ArchiveDescriptor = ArchiveDescriptor {
    name: "agent-iphone-v0.1.0-alpha.18-linux-arm64.tar.gz",
    sha256: Some("a64ba715d6c9ea3778662bf5d01a951eac3adc34df3eeb5c868c499be50a4213"),
};

pub const WINDOWS_X86_64: ArchiveDescriptor = ArchiveDescriptor {
    name: "agent-iphone-v0.1.0-alpha.18-windows-x86_64.zip",
    sha256: Some("ba003ad51abc20e27e55c842a7f007abca915f2460b83c8b43bd1633d268d7d0"),
};

pub const WINDOWS_ARM64: ArchiveDescriptor = ArchiveDescriptor {
    name: "agent-iphone-v0.1.0-alpha.18-windows-arm64.zip",
    sha256: Some("2a6c2060268f8b15db9b714661ac6ef96c3c05119b4212faa3292a21a4aefc28"),
};

/// Companion Android accessibility DEX asset distributed alongside `agent-iphone`.
pub const ANDROID_DEX: ArchiveDescriptor = ArchiveDescriptor {
    name: "classes.dex",
    sha256: Some("6e512cef41d736345e5ddc757f2726e27d349f3c151ff175cfb06586b88a1ec0"),
};

/// Returns the pinned archive descriptor for an OS / architecture pair
/// (using `std::env::consts::{OS, ARCH}` spellings).
pub fn archive_for(os: &str, arch: &str) -> Option<ArchiveDescriptor> {
    match (os, arch) {
        ("macos", "aarch64") => Some(DARWIN_ARM64),
        ("linux", "x86_64") => Some(LINUX_X86_64),
        ("linux", "aarch64") => Some(LINUX_ARM64),
        ("windows", "x86_64") => Some(WINDOWS_X86_64),
        ("windows", "aarch64") => Some(WINDOWS_ARM64),
        _ => None,
    }
}

/// Canonical HTTPS download URL for a pinned [`ArchiveDescriptor`].
pub fn archive_download_url(archive: ArchiveDescriptor) -> String {
    format!("{RELEASE_DOWNLOAD_BASE_URL}/{RELEASE_TAG}/{}", archive.name)
}
