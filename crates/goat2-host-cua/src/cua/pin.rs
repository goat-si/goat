//! The goat-cu driver GOAT 2 runs, pinned by the owner (2026-11-30 16:20, docs/lanes/PART3.md
//! P3-U): release `cua-driver-rs-v0.69.0-goat.1`. `scripts/fetch-cua-driver.sh` downloads the
//! release assets and checks them against SHA256SUMS, these hashes and the SLSA attestation
//! (`gh attestation verify`: built by goat-ci from this commit and tag).

/// goat-cu commit of both the driver binary and the `cua-driver-contract` crate (Cargo.toml).
pub const GOAT_CU_COMMIT: &str = "47b4f00f3bf3e1d96591de3e798e971123a42232";
/// The release tag at [GOAT_CU_COMMIT].
pub const RELEASE_TAG: &str = "cua-driver-rs-v0.69.0-goat.1";
/// goat-ci release run that built and attested the assets (14/14 green incl. slow lanes).
pub const GOAT_CI_RUN_ID: u64 = 46_364_137_574;
/// The version the driver reports in MCP serverInfo and `--version`.
pub const DRIVER_VERSION: &str = "0.69.0-goat.1";

/// One release archive and its sha256 (the release's SHA256SUMS).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Archive {
    pub name: &'static str,
    pub sha256: &'static str,
}

pub const DARWIN_UNIVERSAL: Archive = Archive {
    name: "cua-driver-rs-0.69.0-goat.1-darwin-universal-binary.tar.gz",
    sha256: "39ef7075cc932fe97b6188217cf847a20f418d5041336f92b4d567c7ba53965e",
};
pub const LINUX_ARM64: Archive = Archive {
    name: "cua-driver-rs-0.69.0-goat.1-linux-arm64-binary.tar.gz",
    sha256: "e54bf3e08b7df4e85abacdf28c02fd62f3127e9ef5cb9353ee1b4a6140cb2477",
};
pub const LINUX_X86_64: Archive = Archive {
    name: "cua-driver-rs-0.69.0-goat.1-linux-x86_64-binary.tar.gz",
    sha256: "1b4f1a96232892fbe15a056a31eb77191973c70cbb029444593b4d99be97bf1e",
};
pub const WINDOWS_ARM64: Archive = Archive {
    name: "cua-driver-rs-0.69.0-goat.1-windows-arm64-binary.zip",
    sha256: "c195029491d6a2d6e0b555b4fa18c7ac554d31b3e5cd855d89adaaba2854060e",
};
pub const WINDOWS_X86_64: Archive = Archive {
    name: "cua-driver-rs-0.69.0-goat.1-windows-x86_64-binary.zip",
    sha256: "1793f529571091676ec1ca482d20bb1f6910b29acd33e92d0bab02bdf0999fd7",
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
