//! Starting programs behind GOAT's Vault fence.
//!
//! The host decides whether a program is fenced and builds the policy. This module starts the launcher
//! (`goat2-sandbox-exec --vault-fence --agent-stdio -- program args`), hands it the policy and reads its answer. It
//! does not know what a policy says or what a refusal code means.
//!
//! - [FencedCommand] starts one program behind the fence.
//! - [start_program] starts a provider's program for a driver, and [ProgramFence] says what the start is for.
//! - [FenceRequest] carries the policy of one start and what became of it.
//! - [StartWatch] says when the program of such a start has ended.
//! - [HostFence] is what the host knows. It is installed only while the fence is turned on. Without it, every question
//!   to this module gets the answer that keeps GOAT as it is without a fence.
//! - [program] finds the programs GOAT starts by name.
//! - [UnfencedStart] and [SignInCheck] are for programs that GOAT starts without the fence, and [ProgramRefusal] says why
//!   it does not start one.
//! - [probe_machine] asks the launcher whether this machine can put up a fence at all.
//! - [VaultFenceSupport] is a driver's answer for one account.
//! - [is_from_own_device] says whether a command came from the person's own device, and [Sender] takes that to another
//!   thread. [AccountChange] is a change of the accounts that GOAT saved.
//! - [hold_for_install] keeps everything from starting behind the fence while GOAT installs a program.
//! - [HostFolder] is a folder for temporary files of GOAT itself, which agents do not see.
//! - [Chosen] is what the settings of all accounts lead to, and [AccountFiles] what one account reads. [leads_to] follows the
//!   links in its home.

mod account;
mod command;
mod error;
mod host_folder;
mod launch;
mod links;
mod named;
mod own_device;
pub mod program;
mod registry;
mod request;
mod support;
#[cfg(any(test, feature = "test-support"))]
mod test_support;
mod unfenced;
mod watch;

pub use account::{AccountChange, AccountFiles, Choice, Chosen, FILES_UNKNOWN, RefusedAccount};
pub use command::{
    FENCE_START_TIMEOUT, FencedCommand, StartingChild, StartingStdChild, compile_profile,
    is_loader_variable, probe_machine,
};
pub use error::{FenceFailure, FenceStartError};
pub use host_folder::{
    HostFolder, hide_from_agents, hide_left_folders, host_folder_names, host_folders_for_policy,
    knows_all_host_folders, open_host_folders, own_host_folders,
};
pub use launch::{
    ProgramFence, StartedProgram, copy, open_program, open_program_blocking, refuse_unasked,
    start_program,
};
pub use links::leads_to;
pub use named::{NamedFiles, TOO_MANY_SCRIPTS, files_in_settings, loaded_by_shells};
pub use own_device::{Sender, is_from_own_device, run_as_own_device};
pub use registry::{
    FenceDecision, FenceScope, FolderList, HostFence, InstallHold, PrivateFolder, account_refusal,
    active, agent_writable, begin_install, changes, clear, decide, denied_ports, folders,
    hold_for_install, install, installed, is_fenced, on_install, program_installed,
    program_updated, sign_in_check, unfenced_start,
};
#[cfg(any(test, feature = "test-support"))]
pub use registry::{ThreadFence, fence_for_this_thread};
pub use request::{FenceOutcome, FenceRequest};
pub use support::VaultFenceSupport;
#[cfg(any(test, feature = "test-support"))]
pub use test_support::FixedFence;
pub use unfenced::{ProgramRefusal, SignInCheck, UnfencedStart};
pub use watch::StartWatch;
