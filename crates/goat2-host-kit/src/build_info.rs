//! The host's runtime build stamp (PART_HOT_W2 section 3 rule 6). The facade stamps it once with
//! `goat2_host::server::version()` (its `version.rs` is the only file that reads `GOAT2_BUILD_VERSION` /
//! `GOAT2_BUILD_COMMIT` at compile time) in `goat2-host`'s `main` and `server::start*`. The `goat2` binary
//! compiles `version.rs` itself and hands the version to `goat2_host_cli::cli::run_main`. Crates below the
//! facade read it here, so a new commit does not rebuild them.

use std::sync::OnceLock;

static VERSION: OnceLock<String> = OnceLock::new();

/// Stamps this process's version. The first call wins; later calls are ignored.
pub fn set(version: String) {
    let _ = VERSION.set(version);
}

/// True once [set] ran in this process.
pub fn is_set() -> bool {
    VERSION.get().is_some()
}

/// The stamped version, or this crate's `CARGO_PKG_VERSION` ("0.0.0", the base every workspace
/// crate shares) before [set] ran.
pub fn version() -> String {
    VERSION
        .get()
        .cloned()
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_owned())
}

/// Shared with the desktop packager. Bump on incompatible wire, store, or on-disk helper changes.
pub fn desktop_host_compatibility() -> &'static str {
    include_str!("desktop-host-compatibility.txt").trim()
}
