//! SHA-256 release pin for the standalone `agent-iphone` sidecar binary published to
//! `https://github.com/goat-si/agent-iphone-releases`.
//!
//! Pinned to release tag `v0.1.0-alpha.6`; the binary reports `agent-iphone 0.1.0` from `--version`.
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
pub const RELEASE_TAG: &str = "v0.1.0-alpha.6";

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
    name: "agent-iphone-v0.1.0-alpha.6-darwin-arm64.tar.gz",
    sha256: Some("5d61a8e7c8073d9d2969c7b3af24b7047fc258bee7439bd1d8e1cf9047477898"),
};

pub const LINUX_X86_64: ArchiveDescriptor = ArchiveDescriptor {
    name: "agent-iphone-v0.1.0-alpha.6-linux-x86_64.tar.gz",
    sha256: Some("59c899de131cdc66b573cd52167c74ba702349e229a3cc68933fb888242a1526"),
};

pub const LINUX_ARM64: ArchiveDescriptor = ArchiveDescriptor {
    name: "agent-iphone-v0.1.0-alpha.6-linux-arm64.tar.gz",
    sha256: Some("e8314ca9ecea709132580c31c295e1cda21fbc765b0a19bc647ae1ec1dd6dc7e"),
};

pub const WINDOWS_X86_64: ArchiveDescriptor = ArchiveDescriptor {
    name: "agent-iphone-v0.1.0-alpha.6-windows-x86_64.zip",
    sha256: Some("0276f883ca848ed04cb0a97d9a77a6328780b46922b56e1c931ded137532b97c"),
};

pub const WINDOWS_ARM64: ArchiveDescriptor = ArchiveDescriptor {
    name: "agent-iphone-v0.1.0-alpha.6-windows-arm64.zip",
    sha256: Some("5bc1daf0187704fa360238bf564ce4dab129e522ada389fcd9481d1d9a747559"),
};

/// Companion Android accessibility DEX asset distributed alongside `agent-iphone`.
pub const ANDROID_DEX: ArchiveDescriptor = ArchiveDescriptor {
    name: "classes.dex",
    sha256: Some("0c513d3401260aa97576b06c0fad4a7ce4a9abdf6dc1570bcba8a92c528c9bee"),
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
