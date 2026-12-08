//! SHA-256 release pin for the standalone `agent-iphone` sidecar binary published to
//! `https://github.com/goat-si/agent-iphone-releases`.
//!
//! Pinned to release tag `v0.1.0-alpha.8`; the binary reports `agent-iphone 0.1.0` from `--version`.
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
pub const RELEASE_TAG: &str = "v0.1.0-alpha.8";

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
    name: "agent-iphone-v0.1.0-alpha.8-darwin-arm64.tar.gz",
    sha256: Some("dc5443d7d0f8197ec40b048e7caf1ce2a91dccfda4faed464769138f373de21b"),
};

pub const LINUX_X86_64: ArchiveDescriptor = ArchiveDescriptor {
    name: "agent-iphone-v0.1.0-alpha.8-linux-x86_64.tar.gz",
    sha256: Some("c132655e30e0b1fbed468d8e95516c3ad3a2c9cef62c06bfe0fd73fb762a5b00"),
};

pub const LINUX_ARM64: ArchiveDescriptor = ArchiveDescriptor {
    name: "agent-iphone-v0.1.0-alpha.8-linux-arm64.tar.gz",
    sha256: Some("8f34a8afd95b99bfd00b01ee417b91729bb51dfb47244c5bd4a8f23b42758860"),
};

pub const WINDOWS_X86_64: ArchiveDescriptor = ArchiveDescriptor {
    name: "agent-iphone-v0.1.0-alpha.8-windows-x86_64.zip",
    sha256: Some("6dc6784bb976d5f95eff5c7a1f80d36315a515686505c9a29d21753c23aa1e7f"),
};

pub const WINDOWS_ARM64: ArchiveDescriptor = ArchiveDescriptor {
    name: "agent-iphone-v0.1.0-alpha.8-windows-arm64.zip",
    sha256: Some("4271e601c56830f0581c798f1cd0dfa350e71570f26809f12c1df4898cc195a5"),
};

/// Companion Android accessibility DEX asset distributed alongside `agent-iphone`.
pub const ANDROID_DEX: ArchiveDescriptor = ArchiveDescriptor {
    name: "classes.dex",
    sha256: Some("7ba9ae56dbdaf28fd6f339df18a3b6b6521403e2df3e0ac2cb1ffa45bfd751d8"),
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
