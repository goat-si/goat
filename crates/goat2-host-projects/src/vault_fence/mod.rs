//! Who runs behind the Vault fence, and with which policy.
//!
//! `goat2-sandbox` puts up the fence and `goat2-engine-api` starts programs behind it. This module decides. It knows the
//! setting, the machine, this host's folders and ports, and which sessions run.
//!
//! - `switch` installs a [VaultFence] while the setting is on and clears it when the setting goes off.
//! - `machine` asks the launcher whether this machine can put up the fence.
//! - `records` holds what this host found and made when the fence was turned on.
//! - `policy` turns that into the policy of one start, and `compiled` keeps compiled profiles for later ones.
//! - `programs` and `reach` say which programs a fenced agent could change, and keep it from changing those that GOAT
//!   starts without the fence. `homes` does the same for the homes of accounts, and `list` is the file for both.
//! - `tools` does it for `aws` and `op`, whose settings and installation have to stay unchanged as well.
//! - `keeper` collects what one program needs unchanged, with the packages of Homebrew. `libraries` finds the libraries that a
//!   program loads, `binary` reads their names, and `loader_cache` reads the cache in which Linux finds them.
//! - `eligibility` answers for one session, and later says whether its fence holds.
//! - `servers` puts the MCP servers from GOAT's settings behind the fence in sessions that are not.
//! - `running` lists what runs behind the fence, for as long as this process lives. `background` finds what agents
//!   left running, which no list has.
//!
//! While the setting is off, or [VAULT_FENCE_OFFERED] is false, nothing here makes a folder or starts a program, and every
//! answer is the one GOAT gives without a fence.

mod background;
mod binary;
mod compiled;
mod eligibility;
mod fence;
mod homes;
mod keeper;
mod libraries;
mod list;
mod loader_cache;
mod machine;
mod policy;
mod programs;
mod reach;
// Elsewhere no machine can put up the fence, so nobody makes records there.
#[cfg_attr(not(unix), allow(dead_code, unused_imports))]
mod records;
mod running;
mod servers;
mod switch;
mod tools;

pub use eligibility::{
    FenceWatch, SessionFence, SessionFenceState, SessionGone, SessionInput, SessionRefusal,
    ended_by, for_session, is_enforced, needs_restart, session_status,
};
pub use fence::AskChosen;
pub use fence::VaultFence;
pub use goat2_engine_api::vault_fence::{
    Choice, Chosen, ProgramRefusal, SignInCheck, UnfencedStart,
};
pub use goat2_sandbox::{FenceStatus, FenceUnavailable};
pub use policy::mcp_cache_folder;
pub use servers::{FencedServers, fence_servers, has_fenced_servers};
pub use switch::{current, is_offered, serve, start_early};
#[cfg(any(test, feature = "test-support"))]
pub use {
    compiled::Compile,
    fence::FenceConfig,
    records::{HostEnv, HostFolders},
    running::Running,
    switch::{ThreadVaultFence, vault_fence_for_this_thread},
};

/// Whether the fence is finished. It becomes true with the last part of the feature.
const VAULT_FENCE_READY: bool = false;
/// Whether this build may put agents behind the fence. Until then the setting has no effect. There is none on Windows.
pub const VAULT_FENCE_OFFERED: bool = VAULT_FENCE_READY && cfg!(unix);

#[cfg(all(test, unix))]
mod tests;
