//! The goat-cu driver GOAT 2 runs, pinned by the owner (2026-12-06, docs/lanes/PART3.md
//! P3-U): release `cua-driver-rs-v0.73.1-goat.3`. `scripts/fetch-cua-driver.sh` downloads the
//! release assets and checks them against SHA256SUMS, these hashes and the SLSA attestation
//! (`gh attestation verify`: built by goat-ci from this commit and tag).

/// goat-cu commit of both the driver binary and the `cua-driver-contract` crate (Cargo.toml).
pub const GOAT_CU_COMMIT: &str = "6030bf0bd39cdd86be3c4721315ca570beaa037f";
/// The release tag at [GOAT_CU_COMMIT].
pub const RELEASE_TAG: &str = "cua-driver-rs-v0.73.1-goat.3";
/// goat-ci release run that built and attested the assets (17/17 green incl. slow lanes).
pub const GOAT_CI_RUN_ID: u64 = 47_618_958_649;
/// The version the driver reports in MCP serverInfo and `--version`.
pub const DRIVER_VERSION: &str = "0.73.1-goat.3";

/// One release archive and its sha256 (the release's SHA256SUMS).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Archive {
    pub name: &'static str,
    pub sha256: &'static str,
}

pub const DARWIN_UNIVERSAL: Archive = Archive {
    name: "cua-driver-rs-0.73.1-goat.3-darwin-universal-binary.tar.gz",
    sha256: "14ab852001ec603acc86371238ee072ac9792a1fc2684242922d088f3f9744bb",
};
pub const LINUX_ARM64: Archive = Archive {
    name: "cua-driver-rs-0.73.1-goat.3-linux-arm64-binary.tar.gz",
    sha256: "692ef576eaf504b37e5a45b5af513ceb61f3e0c47c9456395786aa1665381cc3",
};
pub const LINUX_X86_64: Archive = Archive {
    name: "cua-driver-rs-0.73.1-goat.3-linux-x86_64-binary.tar.gz",
    sha256: "1b4f309d9336b0996e93ce32bebd844bce00270fa27d94039921c549bbd51c00",
};
pub const WINDOWS_ARM64: Archive = Archive {
    name: "cua-driver-rs-0.73.1-goat.3-windows-arm64-binary.zip",
    sha256: "5e3b5e373824825d21d1aada7099ade578c0ad3c1ab82dddfb0f189b0d0dc49f",
};
pub const WINDOWS_X86_64: Archive = Archive {
    name: "cua-driver-rs-0.73.1-goat.3-windows-x86_64-binary.zip",
    sha256: "f6139f3a9cb05b66c14c29b7ffed753ae20091c80859e97c94464e3ee22a7aa3",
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
}
