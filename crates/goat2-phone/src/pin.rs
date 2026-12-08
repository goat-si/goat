//! SHA-256 release pin for the standalone `agent-iphone` sidecar binary published to
//! `https://github.com/goat-si/agent-iphone-releases`.
//!
//! Pinned to release tag `v0.1.0-alpha.5`; the binary reports `agent-iphone 0.1.0` from `--version`.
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
pub const RELEASE_TAG: &str = "v0.1.0-alpha.5";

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
    name: "agent-iphone-v0.1.0-alpha.5-darwin-arm64.tar.gz",
    sha256: Some("92910d6d920466809ebd73c9c1f1587f1de2d8c9a63dd5f8271b56f7572a1912"),
};

pub const LINUX_X86_64: ArchiveDescriptor = ArchiveDescriptor {
    name: "agent-iphone-v0.1.0-alpha.5-linux-x86_64.tar.gz",
    sha256: Some("5a80ab0021a6619ea8aca0f138c12192139ab81cf68b76f92ddcf25dbd8004e0"),
};

pub const LINUX_ARM64: ArchiveDescriptor = ArchiveDescriptor {
    name: "agent-iphone-v0.1.0-alpha.5-linux-arm64.tar.gz",
    sha256: Some("1cd54eae2966d2780137adfeb2f0692ea6c66411699f6fe8bac801fc05b7e4bb"),
};

pub const WINDOWS_X86_64: ArchiveDescriptor = ArchiveDescriptor {
    name: "agent-iphone-v0.1.0-alpha.5-windows-x86_64.zip",
    sha256: Some("5418762c0e1238beba2b7bac23cfd6c451edb3422c0d71226e29c821fa28c870"),
};

pub const WINDOWS_ARM64: ArchiveDescriptor = ArchiveDescriptor {
    name: "agent-iphone-v0.1.0-alpha.5-windows-arm64.zip",
    sha256: Some("dadbb2ab0607c010d215e0eaf50be86a830179f360e3fb50875f2f66e09d2b0d"),
};

/// Companion Android accessibility DEX asset distributed alongside `agent-iphone`.
pub const ANDROID_DEX: ArchiveDescriptor = ArchiveDescriptor {
    name: "classes.dex",
    sha256: Some("b8d2fd2a5d63c8b27aa074a6f286ca9d14dd79f5f677fd2900a3b34c8213c5b1"),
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
