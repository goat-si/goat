//! Computer use (lane P3-U). Moved to goat2-host-cua (PART_HOT Wave 1c, W4 lane B1b);
//! `crate::cua::...` and `goat2_host::cua::...` keep resolving.
//!
//! The glue file below stays in the facade at its old path (PART_HOT sections 2 and 4): `desk`
//! opens and answers approval requests on the running `Host`.

pub use goat2_host_cua::*;

pub mod desk;
