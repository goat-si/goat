//! SHA-256 release pin for the standalone `agent-iphone` sidecar binary published to
//! `https://github.com/goat-si/agent-iphone-releases`.
//!
//! Pinned to release tag `v0.1.0-alpha.20`; the binary reports `agent-iphone 0.1.0` from `--version`.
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
pub const RELEASE_TAG: &str = "v0.1.0-alpha.20";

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
    name: "agent-iphone-v0.1.0-alpha.20-darwin-arm64.tar.gz",
    sha256: Some("d16f9ae6add7617eb0a232cbe6dd7fb92b7632dd1da17af10bf8567f8b4b258b"),
};

pub const LINUX_X86_64: ArchiveDescriptor = ArchiveDescriptor {
    name: "agent-iphone-v0.1.0-alpha.20-linux-x86_64.tar.gz",
    sha256: Some("67702e71b486e084e666c5debc743ca0a7f1b762bf36403d34d6ebce93513879"),
};

pub const LINUX_ARM64: ArchiveDescriptor = ArchiveDescriptor {
    name: "agent-iphone-v0.1.0-alpha.20-linux-arm64.tar.gz",
    sha256: Some("8441792fca6b35e87861a584f615e399f8fd64ba3c67e9e076523f52a4fd53b6"),
};

pub const WINDOWS_X86_64: ArchiveDescriptor = ArchiveDescriptor {
    name: "agent-iphone-v0.1.0-alpha.20-windows-x86_64.zip",
    sha256: Some("bc29e8db4430080dfb395c8f4015f12085f7b1e9acd3cccffc6e801c225eac0f"),
};

pub const WINDOWS_ARM64: ArchiveDescriptor = ArchiveDescriptor {
    name: "agent-iphone-v0.1.0-alpha.20-windows-arm64.zip",
    sha256: Some("fd730979e52499cb73d1d0bbe1117c96cfcc337e15908d38595ece4fabe82871"),
};

/// Companion Android accessibility DEX asset distributed alongside `agent-iphone`.
pub const ANDROID_DEX: ArchiveDescriptor = ArchiveDescriptor {
    name: "classes.dex",
    sha256: Some("a7c4e9e38ded224ff07c586cb903f871c527fb4ab8f1b9e635e834ed731b3677"),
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
