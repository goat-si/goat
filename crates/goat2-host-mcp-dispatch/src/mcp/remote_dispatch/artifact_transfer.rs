//! `artifact.pull` and `artifact.push`: goat2-host-core's sessions, and the owner side and the keyed caller side here.

use super::*;
use crate::api::{ArtifactPullArgs, ArtifactPushArgs};

pub use goat2_host_core::mcp::remote_dispatch::artifact_transfer::*;

#[path = "artifact_transfer_caller.rs"]
mod caller;
pub use caller::{pull, push};

#[path = "artifact_transfer_owner.rs"]
mod owner;
pub(super) use owner::{owner_open, owner_put_begin, owner_put_chunk, owner_read};
