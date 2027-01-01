//! Turn checkpoints and Changes tab diffs, re-exported by `goat2_host::checkpoint`.

// Linked so its isolation runs before the tests.
#[cfg(test)]
use goat2_host_testkit as _;

mod checkpoint;

pub use checkpoint::*;
