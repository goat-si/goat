//! Forge credentials, pull requests and Git actions for the GOAT host.

// Linked so its isolation runs before the tests.
#[cfg(test)]
use goat2_host_testkit as _;

mod forge;

pub use forge::*;

use goat2_host_secrets as secrets;
use goat2_host_worktree as worktree;
