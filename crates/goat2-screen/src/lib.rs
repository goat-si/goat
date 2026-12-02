//! Host-side screen and code cell process management.

pub mod app_port;
pub mod child;
pub mod goat_port;
pub mod journal;
pub mod relay;
pub mod supervisor;
mod tabs;
#[doc(hidden)]
pub mod test_support;
pub mod win_sandbox;

/// A new random id with a readable prefix, such as `cj_1f0c...` or `obs_1f0c...`.
pub(crate) fn new_id(prefix: &str) -> String {
    format!("{prefix}_{}", uuid::Uuid::new_v4().simple())
}
