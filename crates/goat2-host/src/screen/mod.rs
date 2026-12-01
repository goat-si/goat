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
