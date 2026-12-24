//! Starting programs behind GOAT's Vault fence.
//!
//! The host decides whether a program is fenced and builds the policy. This module starts the launcher
//! (`goat2-sandbox-exec --vault-fence --agent-stdio -- program args`), hands it the policy and reads its answer. It
//! does not know what a policy says or what a refusal code means.
//!
//! - [FencedCommand] starts one program behind the fence.
//! - [FenceRequest] carries the policy of one start and what became of it.
//! - [StartWatch] says when the program of such a start has ended.
//! - [HostFence] is what the host knows. It is installed only while the fence is turned on. Without it, every question
//!   to this module gets the answer that keeps GOAT as it is without a fence.
//! - [program] finds the programs GOAT starts by name.
//! - [UnfencedStart] and [SignInCheck] are for programs that GOAT starts without the fence, and [ProgramRefusal] says why
//!   it does not start one.
//! - [probe_machine] asks the launcher whether this machine can put up a fence at all.
//! - [VaultFenceSupport] is a driver's answer for one account.
//! - [Chosen] is what the settings of all accounts lead to, and [AccountFiles] what one account reads. [leads_to] follows the
//!   links in its home.

mod account;
mod command;
mod error;
mod links;
pub mod program;
mod registry;
mod request;
mod support;
#[cfg(test)]
mod test_support;
mod unfenced;
mod watch;

pub use account::{AccountFiles, Choice, Chosen, FILES_UNKNOWN, RefusedAccount};
pub use command::{
    FENCE_START_TIMEOUT, FencedCommand, StartingChild, StartingStdChild, is_loader_variable,
    probe_machine,
};
pub use error::{FenceFailure, FenceStartError};
pub use links::leads_to;
pub use registry::{
    FenceDecision, FenceScope, FolderList, HostFence, account_refusal, agent_writable, clear,
    decide, denied_ports, folders, install, installed, is_fenced, program_installed,
    program_updated, sign_in_check, unfenced_start,
};
#[cfg(any(test, feature = "test-support"))]
pub use registry::{ThreadFence, fence_for_this_thread};
pub use request::{FenceOutcome, FenceRequest};
pub use support::VaultFenceSupport;
pub use unfenced::{ProgramRefusal, SignInCheck, UnfencedStart};
pub use watch::StartWatch;
