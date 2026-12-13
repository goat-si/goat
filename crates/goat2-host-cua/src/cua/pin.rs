//! The goat-cu driver GOAT 2 runs, pinned by the owner (2026-12-10, docs/lanes/PART3.md
//! P3-U): release `cua-driver-rs-v0.73.1-goat.15`. `scripts/fetch-cua-driver.sh` downloads the
//! release assets from the public binary release repo [RELEASES_REPO] and checks them against SHA256SUMS,
//! these hashes and the SLSA attestation (`gh attestation verify --bundle`, offline from the release's
//! Sigstore bundle: built by goat-ci in [SOURCE_REPO] from this commit and tag). The source
//! repository is private, so nothing here or in the fetch script may need access to it.

/// Public binary-only release repository for goat-cu: every driver download comes from here.
pub const RELEASES_REPO: &str = "goat-si/goat-cu";
/// Private source repository: the identity the build provenance names, never contacted.
pub const SOURCE_REPO: &str = "goat-si/goat-cu-src";

/// goat-cu-src commit of both the driver binary and the `cua-driver-contract` crate (Cargo.toml).
pub const GOAT_CU_COMMIT: &str = "239c8d9efb912862d890d627399fe523eec0c24a";
/// The release tag at [GOAT_CU_COMMIT].
pub const RELEASE_TAG: &str = "cua-driver-rs-v0.73.1-goat.15";
/// goat-ci release run that built and attested the assets (5 platforms attested).
pub const GOAT_CI_RUN_ID: u64 = 49_163_001_772;
/// The version the driver reports in MCP serverInfo and `--version`.
pub const DRIVER_VERSION: &str = "0.73.1-goat.15";

/// One release archive and its sha256 (the release's SHA256SUMS).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Archive {
    pub name: &'static str,
    pub sha256: &'static str,
}

pub const DARWIN_UNIVERSAL: Archive = Archive {
    name: "cua-driver-rs-0.73.1-goat.15-darwin-universal-binary.tar.gz",
    sha256: "bc25c2cd12c38e206fcf663b8b1ae3484ccf9ca2e9e37e9fe786f6ac9e60d242",
};
pub const LINUX_ARM64: Archive = Archive {
    name: "cua-driver-rs-0.73.1-goat.15-linux-arm64-binary.tar.gz",
    sha256: "490c52a36b7488aea9b3bf4d6ac08f30e67f46de3d7ca875636747a4813bf46d",
};
pub const LINUX_X86_64: Archive = Archive {
    name: "cua-driver-rs-0.73.1-goat.15-linux-x86_64-binary.tar.gz",
    sha256: "349c711c03527c97437c55571698533a5c5facbda11785c291536055b45d1471",
};
pub const WINDOWS_ARM64: Archive = Archive {
    name: "cua-driver-rs-0.73.1-goat.15-windows-arm64-binary.zip",
    sha256: "29d16709da6ade02aad52711d804235d406f5c270a23c39df32a2c0e1de2865a",
};
pub const WINDOWS_X86_64: Archive = Archive {
    name: "cua-driver-rs-0.73.1-goat.15-windows-x86_64-binary.zip",
    sha256: "fb7f089f64e67c0e24d82b763778b80c3e8c285bf0f0e91e16fcb700308bbbd2",
};

/// The archive for an OS / arch pair (Rust `std::env::consts` spelling); None where goat-cu
/// ships no driver.
pub fn archive_for(os: &str, arch: &str) -> Option<Archive> {
    match (os, arch) {
        ("macos", "aarch64" | "x86_64") => Some(DARWIN_UNIVERSAL),
        ("linux", "aarch64") => Some(LINUX_ARM64),
        ("linux", "x86_64") => Some(LINUX_X86_64),
        ("windows", "aarch64") => Some(WINDOWS_ARM64),
        ("windows", "x86_64") => Some(WINDOWS_X86_64),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// scripts/fetch-cua-driver.sh downloads and verifies what the host pins: a bump that
    /// changes one and not the other fails here.
    #[test]
    fn the_fetch_script_pins_the_same_release() {
        let script = include_str!("../../../../scripts/fetch-cua-driver.sh");
        assert!(script.contains(&format!("TAG=\"{RELEASE_TAG}\"")));
        assert!(script.contains(&format!("VERSION=\"{DRIVER_VERSION}\"")));
        assert!(script.contains(&format!("COMMIT=\"{GOAT_CU_COMMIT}\"")));
        for archive in [
            DARWIN_UNIVERSAL,
            LINUX_ARM64,
            LINUX_X86_64,
            WINDOWS_ARM64,
            WINDOWS_X86_64,
        ] {
            assert!(
                script.contains(&format!("SHA256={}", archive.sha256)),
                "{}",
                archive.name
            );
            let platform = archive
                .name
                .strip_prefix(&format!("cua-driver-rs-{DRIVER_VERSION}-"))
                .and_then(|rest| rest.split_once("-binary"))
                .map(|(platform, _)| platform)
                .unwrap();
            assert!(
                script.contains(&format!("PLATFORM={platform};"))
                    || script.contains(&format!("{platform})")),
                "{platform}"
            );
        }
        assert!(RELEASE_TAG.ends_with(DRIVER_VERSION));
    }

    #[test]
    fn every_supported_host_has_an_archive() {
        assert_eq!(archive_for("macos", "aarch64"), Some(DARWIN_UNIVERSAL));
        assert_eq!(archive_for("macos", "x86_64"), Some(DARWIN_UNIVERSAL));
        assert_eq!(archive_for("windows", "aarch64"), Some(WINDOWS_ARM64));
        assert_eq!(archive_for("linux", "riscv64"), None);
    }

    /// goat-cu is private: downloads come from the public binary mirror and the provenance is
    /// checked offline from the mirrored Sigstore bundle, never through the source repository.
    #[test]
    fn the_fetch_script_downloads_from_the_public_mirror_only() {
        let script = include_str!("../../../../scripts/fetch-cua-driver.sh");
        assert_eq!(RELEASES_REPO, "goat-si/goat-cu");
        assert_eq!(SOURCE_REPO, "goat-si/goat-cu-src");
        assert!(script.contains(&format!("RELEASES_REPO=\"{RELEASES_REPO}\"")));
        assert!(script.contains(&format!("SOURCE_REPO=\"{SOURCE_REPO}\"")));
        assert!(script.contains("attestation verify \"$ARCHIVE\" --bundle \"$BUNDLE\""));
        assert!(!script.contains("release download"));
    }
}
