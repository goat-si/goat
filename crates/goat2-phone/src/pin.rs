//! SHA-256 pins for `https://github.com/goat-si/agent-iphone-releases`. [`crate::provision`]
//! requires a digest before downloading or executing release assets.

/// Public GitHub repository hosting prebuilt `agent-iphone` sidecar release archives.
pub const RELEASES_REPO: &str = "goat-si/agent-iphone-releases";

/// Strictly HTTPS release asset base URL for [`RELEASES_REPO`].
pub const RELEASE_DOWNLOAD_BASE_URL: &str =
    "https://github.com/goat-si/agent-iphone-releases/releases/download";

/// Binary `--version` omits the prerelease suffix in [`RELEASE_TAG`] and asset names. The cache
/// manifest pins the exact archive name and digest.
pub const SIDECAR_VERSION: &str = "0.1.0";

/// Release tag corresponding to [`SIDECAR_VERSION`].
pub const RELEASE_TAG: &str = "v0.1.0-alpha.30";

/// Release asset and optional lowercase SHA-256 hex digest. Missing digests disable both cache
/// resolution and auto-install.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArchiveDescriptor {
    pub name: &'static str,
    pub sha256: Option<&'static str>,
}

pub const DARWIN_ARM64: ArchiveDescriptor = ArchiveDescriptor {
    name: "agent-iphone-v0.1.0-alpha.30-darwin-arm64.tar.gz",
    sha256: Some("2e0aaff43c138c4e9940343625c7fe116e800a96579ff6e4d33c67bd04d60ec6"),
};

pub const LINUX_X86_64: ArchiveDescriptor = ArchiveDescriptor {
    name: "agent-iphone-v0.1.0-alpha.30-linux-x86_64.tar.gz",
    sha256: Some("dbdd0e665029ce22b9c38d99f9ac7b7ec9527895613be00f61b322d84842ffb1"),
};

pub const LINUX_ARM64: ArchiveDescriptor = ArchiveDescriptor {
    name: "agent-iphone-v0.1.0-alpha.30-linux-arm64.tar.gz",
    sha256: Some("22c07321fb40133a20b234c051e5744305f9004cbb56b008b3304ee3eb781955"),
};

pub const WINDOWS_X86_64: ArchiveDescriptor = ArchiveDescriptor {
    name: "agent-iphone-v0.1.0-alpha.30-windows-x86_64.zip",
    sha256: Some("b0b4ead879357b1fb3a027d421d6fd2c70663142ffa2d9d5ea6e4c7f968d9356"),
};

pub const WINDOWS_ARM64: ArchiveDescriptor = ArchiveDescriptor {
    name: "agent-iphone-v0.1.0-alpha.30-windows-arm64.zip",
    sha256: Some("cbd775a4b509cf1c18f4c78cf16b41d063097a3b6e61e33f4f4af782e91e0b6c"),
};

/// Companion Android accessibility DEX asset distributed alongside `agent-iphone`.
pub const ANDROID_DEX: ArchiveDescriptor = ArchiveDescriptor {
    name: "classes.dex",
    sha256: Some("a74800a0c8b33edec7c5242325f6d28806562ba5bb08b5bcf52f7799c57c84e2"),
};

/// Resolve a pin using `std::env::consts::{OS, ARCH}` spellings.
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
