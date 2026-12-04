//! Computer use (lane P3-U). Moved to goat2-host-cua (PART_HOT Wave 1c); `crate::cua::...` and
//! `goat2_host::cua::...` keep resolving.
//!
//! The two glue files below stay in the facade at their old paths (PART_HOT sections 2 and 4): `desk`
//! opens and answers approval requests on the running `Host`, and `desktop_apps` mints app icon URLs
//! through the facade's asset service.

pub use goat2_host_cua::*;

pub mod desk;
pub mod desktop_apps;
