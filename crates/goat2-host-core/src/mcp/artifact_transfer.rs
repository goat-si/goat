//! `artifact.pull` and `artifact.push`: peer transfer and session helpers live in
//! `goat2_host_ports::mcp::artifact_transfer`; the host-bound owner side is here, the
//! caller side is goat2-host-mcp-dispatch's.

use super::*;
use goat2_host_peer::rpc::ArtifactOpened;
#[cfg(test)]
use std::io::Write;

pub use goat2_host_ports::mcp::artifact_transfer::*;

#[path = "artifact_transfer_owner.rs"]
mod owner;
pub(crate) use owner::{owner_open, owner_put_begin, owner_put_chunk, owner_read};
pub(crate) use protocol::PutReceipt;

#[cfg(test)]
#[path = "artifact_transfer_tests.rs"]
mod tests;
