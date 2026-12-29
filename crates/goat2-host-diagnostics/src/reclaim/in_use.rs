//! Which paths the person's own processes have open, run from or work in. An old file can still be
//! in use: reading or executing it changes neither its write nor its change time.

use std::collections::BTreeSet;
use std::path::PathBuf;

#[cfg(all(test, unix))]
pub(super) use goat2_engine_api::open_paths::each_listed;
pub(super) use goat2_engine_api::open_paths::holds;
pub use goat2_engine_api::open_paths::{Holder, holder_within, holders};

/// The open paths, or None when that cannot be told (then nothing is removed).
pub(super) type OpenPaths = Option<BTreeSet<PathBuf>>;

pub(super) fn open_paths() -> OpenPaths {
    #[cfg(windows)]
    {
        // Windows refuses to rename a folder with an open file in it, which the removal does first.
        Some(BTreeSet::new())
    }
    #[cfg(not(windows))]
    {
        goat2_engine_api::open_paths::open_paths()
    }
}

#[cfg(all(test, unix))]
pub(super) fn parse_lsof(out: &str, own_pid: u32) -> OpenPaths {
    let mut open = BTreeSet::new();
    each_listed(out, own_pid, &mut |_, path| {
        open.insert(path);
    })?;
    Some(open)
}

#[cfg(all(test, unix))]
#[path = "in_use_tests.rs"]
mod tests;
