//! Moved to goat2-host-cli (PART_HOT Wave 2, W2-cli); `crate::cli::...` and `goat2_host::cli::...` keep
//! resolving. `bin/goat2.rs` stamps the build info, then calls `run_args` there without this facade.

pub use goat2_host_cli::cli::*;
