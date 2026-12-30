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
pub const RELEASE_TAG: &str = "v0.1.0-alpha.29";

/// Release asset and optional lowercase SHA-256 hex digest. Missing digests disable both cache
/// resolution and auto-install.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArchiveDescriptor {
    pub name: &'static str,
    pub sha256: Option<&'static str>,
}

pub const DARWIN_ARM64: ArchiveDescriptor = ArchiveDescriptor {
    name: "agent-iphone-v0.1.0-alpha.29-darwin-arm64.tar.gz",
    sha256: Some("39e75aebf47056d8c3571ca276b84abb2eb566eeb6c14fefaec11d9ac983f5c9"),
};

pub const LINUX_X86_64: ArchiveDescriptor = ArchiveDescriptor {
    name: "agent-iphone-v0.1.0-alpha.29-linux-x86_64.tar.gz",
    sha256: Some("7bc43fd0e4db44be06f30dfc639fee5e4d7010c2219740d8cbd7a738c0a14374"),
};

pub const LINUX_ARM64: ArchiveDescriptor = ArchiveDescriptor {
    name: "agent-iphone-v0.1.0-alpha.29-linux-arm64.tar.gz",
    sha256: Some("ec97de67db1f9bc7a1ce2ccfb9dcbdac9ff1df3e45855891f82df030f31d7d96"),
};

pub const WINDOWS_X86_64: ArchiveDescriptor = ArchiveDescriptor {
    name: "agent-iphone-v0.1.0-alpha.29-windows-x86_64.zip",
    sha256: Some("829f442fe3249e5233307693c83516c9195b568c20d9f7230f36c41dd9ba5bdd"),
};

pub const WINDOWS_ARM64: ArchiveDescriptor = ArchiveDescriptor {
    name: "agent-iphone-v0.1.0-alpha.29-windows-arm64.zip",
    sha256: Some("b3dc7b262ce6d981d39bd95145f12fed76a24da332184a805d106694e10847e2"),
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
