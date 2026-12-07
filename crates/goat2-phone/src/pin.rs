//! SHA-256 release pin for the standalone `agent-iphone` sidecar binary published to
//! `https://github.com/goat-si/agent-iphone-releases`.
//!
//! All `sha256` entries remain `None` until the first public release tag (`v0.1.0-alpha.1`) is
//! cut and attested; [`crate::provision`] fails closed whenever `sha256` is `None` and never
//! downloads or executes unverified bytes.

/// Public GitHub repository hosting prebuilt `agent-iphone` sidecar release archives.
pub const RELEASES_REPO: &str = "goat-si/agent-iphone-releases";

/// Strictly HTTPS release asset base URL for [`RELEASES_REPO`].
pub const RELEASE_DOWNLOAD_BASE_URL: &str =
    "https://github.com/goat-si/agent-iphone-releases/releases/download";

/// Pinned `agent-iphone` sidecar version reported by `agent-iphone --version`.
pub const SIDECAR_VERSION: &str = "0.1.0-alpha.1";

/// Release tag corresponding to [`SIDECAR_VERSION`].
pub const RELEASE_TAG: &str = "v0.1.0-alpha.1";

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
    name: "agent-iphone-0.1.0-alpha.1-darwin-arm64.tar.gz",
    sha256: None,
};

pub const LINUX_X86_64: ArchiveDescriptor = ArchiveDescriptor {
    name: "agent-iphone-0.1.0-alpha.1-linux-x86_64.tar.gz",
    sha256: None,
};

pub const LINUX_ARM64: ArchiveDescriptor = ArchiveDescriptor {
    name: "agent-iphone-0.1.0-alpha.1-linux-arm64.tar.gz",
    sha256: None,
};

pub const WINDOWS_X86_64: ArchiveDescriptor = ArchiveDescriptor {
    name: "agent-iphone-0.1.0-alpha.1-windows-x86_64.zip",
    sha256: None,
};

pub const WINDOWS_ARM64: ArchiveDescriptor = ArchiveDescriptor {
    name: "agent-iphone-0.1.0-alpha.1-windows-arm64.zip",
    sha256: None,
};

/// Companion Android accessibility DEX asset distributed alongside `agent-iphone`.
pub const ANDROID_DEX: ArchiveDescriptor = ArchiveDescriptor {
    name: "classes.dex",
    sha256: None,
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
