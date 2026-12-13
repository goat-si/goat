//! `artifact.pull` and `artifact.push`: pure session/dir helpers live in
//! `goat2_host_ports::mcp::artifact_transfer`; host-bound owner/caller live in submodules.

use super::*;
use crate::api::{ArtifactPullArgs, ArtifactPushArgs};
use base64::Engine as _;
use goat2_host_peer::rpc::{
    ARTIFACT_CHUNK_BYTES, ArtifactBytes, ArtifactOpened, ArtifactPutProgress, ArtifactPutStarted,
};
use std::io::{self, Seek, SeekFrom, Write};

pub use goat2_host_ports::mcp::artifact_transfer::*;

#[path = "artifact_transfer_owner.rs"]
mod owner;
pub(crate) use owner::{PutReceipt, owner_open, owner_put_begin, owner_put_chunk, owner_read};

#[path = "artifact_transfer_caller.rs"]
mod caller;
pub use caller::{pull, push};

#[cfg(test)]
#[path = "artifact_transfer_tests.rs"]
mod tests;
