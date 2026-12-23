//! Host health, diagnostics, stray process cleanup, structured `host.jsonl` logging,
//! and storage usage/compaction consent guard (CORE-P6-H1).
//!
//! host_log, storage and strays (PART_HOT Wave 1a) and `HostDiagnostics` (Wave 2 W2-boot; its
//! snapshot reads the version from goat2-host-kit's build info) live in `goat2-host-diagnostics`;
//! this module re-exports them. The forge quota rows are goat2-host-ports' (`forge/quota_diagnostics.rs`).

pub use goat2_host_diagnostics::*;
pub(crate) use goat2_host_ports::forge::quota_diagnostics::{
    forge_quota_diagnostics, forge_spend_log_fields,
};
