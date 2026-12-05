//! The goat-cu driver GOAT 2 runs, pinned by the owner (2026-12-05, docs/lanes/PART3.md
//! P3-U): release `cua-driver-rs-v0.73.1-goat.2`. `scripts/fetch-cua-driver.sh` downloads the
//! release assets and checks them against SHA256SUMS, these hashes and the SLSA attestation
//! (`gh attestation verify`: built by goat-ci from this commit and tag).

/// goat-cu commit of both the driver binary and the `cua-driver-contract` crate (Cargo.toml).
pub const GOAT_CU_COMMIT: &str = "c4a51c8e331f1df79652bac5b080244dd1eeaeff";
/// The release tag at [GOAT_CU_COMMIT].
pub const RELEASE_TAG: &str = "cua-driver-rs-v0.73.1-goat.2";
/// goat-ci release run that built and attested the assets (14/14 green incl. slow lanes).
pub const GOAT_CI_RUN_ID: u64 = 47_524_690_381;
/// The version the driver reports in MCP serverInfo and `--version`.
pub const DRIVER_VERSION: &str = "0.73.1-goat.2";

/// One release archive and its sha256 (the release's SHA256SUMS).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Archive {
    pub name: &'static str,
    pub sha256: &'static str,
}

pub const DARWIN_UNIVERSAL: Archive = Archive {
    name: "cua-driver-rs-0.73.1-goat.2-darwin-universal-binary.tar.gz",
    sha256: "5882a0a3313e8a7bae54d1ee42862bd00c5a3d2f53c69740aa7cd024d4958de7",
};
pub const LINUX_ARM64: Archive = Archive {
    name: "cua-driver-rs-0.73.1-goat.2-linux-arm64-binary.tar.gz",
    sha256: "b749f8ad1fa224f181960bd41d1aba98da540c94e44c9bb604bcced0f6bc8dd9",
};
pub const LINUX_X86_64: Archive = Archive {
    name: "cua-driver-rs-0.73.1-goat.2-linux-x86_64-binary.tar.gz",
    sha256: "f003d4f401edcb71d30304884dee70e7174549c3dcf5a856c152a1b9270daf3c",
};
pub const WINDOWS_ARM64: Archive = Archive {
    name: "cua-driver-rs-0.73.1-goat.2-windows-arm64-binary.zip",
    sha256: "4bf02b8f4aed62a4564448dac107744eb397adf551692cc532f2545dfbe6a3ea",
};
pub const WINDOWS_X86_64: Archive = Archive {
    name: "cua-driver-rs-0.73.1-goat.2-windows-x86_64-binary.zip",
    sha256: "9f45747435afe6ee69b020a4c5b0a19a5521f97b8a26e639d6a3cee529a812b2",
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
