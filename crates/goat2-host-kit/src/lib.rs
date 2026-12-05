//! GOAT 2 host kit: small leaf modules moved out of goat2-host (PART_HOT Wave 0a,
//! `docs/structure/41_host_crates.md`). goat2-host re-exports each module at its old path.

pub mod alias;
pub mod auth;
pub mod build_info;
pub mod heap;
pub mod http_guard;
pub mod keep_awake;
pub mod net;
#[cfg(windows)]
pub mod owner_acl;
pub mod power;
pub mod pressure;
/// Registration status for native pressure hints. Missing essential hints require fast sampling.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PressureEventCoverage {
    pub essential: bool,
    pub power: bool,
}
#[cfg(target_os = "linux")]
pub mod pressure_events;
#[cfg(windows)]
#[path = "pressure_events_windows.rs"]
pub mod pressure_events;
#[cfg(target_os = "macos")]
#[path = "pressure_events_macos.rs"]
pub mod pressure_events;
pub mod settings;
pub mod staging;
pub mod stall;
pub mod thermal;
pub mod util;
