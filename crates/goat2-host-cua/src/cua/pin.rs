//! The goat-cu driver GOAT 2 runs, pinned by the owner (2026-12-07, docs/lanes/PART3.md
//! P3-U): release `cua-driver-rs-v0.73.1-goat.6`. `scripts/fetch-cua-driver.sh` downloads the
//! release assets and checks them against SHA256SUMS, these hashes and the SLSA attestation
//! (`gh attestation verify`: built by goat-ci from this commit and tag).

/// goat-cu commit of both the driver binary and the `cua-driver-contract` crate (Cargo.toml).
pub const GOAT_CU_COMMIT: &str = "0c667f0b62ffb57bc7e2eacc35778afb150fc716";
/// The release tag at [GOAT_CU_COMMIT].
pub const RELEASE_TAG: &str = "cua-driver-rs-v0.73.1-goat.6";
/// goat-ci release run that built and attested the assets (14/14 green, 5 platforms attested).
pub const GOAT_CI_RUN_ID: u64 = 47_764_380_159;
/// The version the driver reports in MCP serverInfo and `--version`.
pub const DRIVER_VERSION: &str = "0.73.1-goat.6";

/// One release archive and its sha256 (the release's SHA256SUMS).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Archive {
    pub name: &'static str,
    pub sha256: &'static str,
}

pub const DARWIN_UNIVERSAL: Archive = Archive {
    name: "cua-driver-rs-0.73.1-goat.6-darwin-universal-binary.tar.gz",
    sha256: "c0f3b36b3fdff6d761ff3327fc83dcfb6b96547665058e8f0ef10d1e234787fc",
};
pub const LINUX_ARM64: Archive = Archive {
    name: "cua-driver-rs-0.73.1-goat.6-linux-arm64-binary.tar.gz",
    sha256: "b690c842ebb25e66bf9d6ce6b7978eb01e6dede96c2e89c0eb2d395046ab3c31",
};
pub const LINUX_X86_64: Archive = Archive {
    name: "cua-driver-rs-0.73.1-goat.6-linux-x86_64-binary.tar.gz",
    sha256: "33e2e9ecab83542d0e0c6f30c5446f36180556e1242db9aa65e44fc3a1e27a52",
};
pub const WINDOWS_ARM64: Archive = Archive {
    name: "cua-driver-rs-0.73.1-goat.6-windows-arm64-binary.zip",
    sha256: "8ccdd7c58b039520eadf9c7bac3cf818d11fc25e65494199933e1f186b869ea7",
};
pub const WINDOWS_X86_64: Archive = Archive {
    name: "cua-driver-rs-0.73.1-goat.6-windows-x86_64-binary.zip",
    sha256: "46d5a99f2b146d56815ed9a1eb2241d0acb772ccedca5c00e7f545bff8226e9f",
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
