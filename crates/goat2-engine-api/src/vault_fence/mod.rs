//! Starting programs behind GOAT's Vault fence.
//!
//! The host decides whether a program is fenced and builds the policy. This module starts the launcher
//! (`goat2-sandbox-exec --vault-fence --agent-stdio -- program args`), hands it the policy and reads its answer. It
//! does not know what a policy says or what a refusal code means.
//!
//! - [FencedCommand] starts one program behind the fence.
//! - [FenceRequest] carries the policy of one start and what became of it.
//! - [HostFence] is what the host knows. It is installed only while the fence is turned on. Without it, every question
//!   to this module gets the answer that keeps GOAT as it is without a fence.
//! - [program] finds the programs GOAT starts by name.

mod command;
mod error;
pub mod program;
mod registry;
mod request;
#[cfg(test)]
mod test_support;

pub use command::{FENCE_START_TIMEOUT, FencedCommand, StartingChild, StartingStdChild};
pub use error::{FenceFailure, FenceStartError};
pub use registry::{
    FenceDecision, FenceScope, FolderList, HostFence, agent_writable, clear, decide, denied_ports,
    folders, install, installed,
};
#[cfg(any(test, feature = "test-support"))]
pub use registry::{ThreadFence, fence_for_this_thread};
pub use request::{FenceOutcome, FenceRequest};
