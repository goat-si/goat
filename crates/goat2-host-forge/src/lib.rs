//! Forge credentials, pull requests and Git actions for the GOAT host.

mod forge;

pub use forge::*;

use goat2_host_secrets as secrets;
use goat2_host_worktree as worktree;
