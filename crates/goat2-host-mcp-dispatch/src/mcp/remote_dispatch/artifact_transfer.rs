//! `artifact.pull` and `artifact.push`: goat2-host-core's sessions and owner side, and the keyed caller side here.

use super::*;
use crate::api::{ArtifactPullArgs, ArtifactPushArgs};

pub use goat2_host_core::mcp::remote_dispatch::artifact_transfer::*;

#[path = "artifact_transfer_caller.rs"]
mod caller;
pub use caller::{pull, push};
