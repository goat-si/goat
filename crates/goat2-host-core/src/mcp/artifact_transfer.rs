//! `artifact.pull` and `artifact.push`: peer transfer and session helpers live in
//! `goat2_host_ports::mcp::artifact_transfer`; both host-bound sides are goat2-host-mcp-dispatch's.

pub use goat2_host_ports::mcp::artifact_transfer::*;

#[cfg(test)]
#[path = "artifact_transfer_tests.rs"]
mod tests;
