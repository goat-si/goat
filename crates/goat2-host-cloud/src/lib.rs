//! Cloud agents (`goat2-host-cloud`, layer 6): agents that run on a provider's machines under one of this machine's
//! accounts. The facade installs [cloud::CloudRuntimeDispatch] on `HostOptions::cloud_runtime`.
//!
//! Shared rules live in [cloud], one module per concern. Each provider is one file in [drivers], and a driver gets
//! everything it needs from its [drivers::DriverCall].

// Linked so its isolation runs before the tests.
#[cfg(test)]
use goat2_host_testkit as _;

pub mod cloud;
pub mod drivers;
pub mod terminal_mirror;
