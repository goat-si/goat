//! GOAT 2 host: device and simulator hub (local iOS Simulator / Android device service, device hub and
//! agent-device proxies, toolchain installs), moved out of goat2-host (PART_HOT Wave 2,
//! `docs/lanes/PART_HOT_W2.md`). goat2-host re-exports it at `goat2_host::device`. The module keeps its old
//! folder (`src/device/`) so every moved file is a pure git rename.

pub(crate) use goat2_host_kit::{http_guard, util};

mod device;
pub mod physical_ios;

pub use device::*;
