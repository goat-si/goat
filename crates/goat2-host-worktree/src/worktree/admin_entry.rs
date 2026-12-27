//! Removing git's own entry of one worktree, `<common git dir>/worktrees/<name>`.
//!
//! Agents can write to a repository's git folder. One that swaps a folder on the way for a link after GOAT looked at the entry
//! could otherwise have GOAT remove a folder of the same name somewhere else. So on Unix GOAT holds the folder with the
//! entries open and works only from there.

use std::ffi::OsStr;
use std::io;
use std::path::Path;

/// What became of an entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Removed {
    Yes,
    /// It is locked.
    Locked,
    /// Its `gitdir` file is not the one that was asked for.
    Other,
}

/// Longer than any path.
#[cfg(unix)]
const MAX_GITDIR_BYTES: u64 = 64 * 1024;

/// Remove the entry `name` in `entries` when `is_it` says so of what its `gitdir` file holds.
#[cfg(unix)]
pub(crate) fn remove(
    entries: &Path,
    name: &OsStr,
    is_it: impl FnOnce(&str) -> bool,
) -> io::Result<Removed> {
    use std::io::Read as _;

    let entries = goat2_host_kit::fenced_files::named_by_git::hold(entries)?;
    let entry = entries.child(name)?;
    let gitdir = entry.open_file(OsStr::new("gitdir"))?;
    // Reading a pipe would wait for as long as an agent likes.
    if !gitdir.metadata()?.is_file() {
        return Ok(Removed::Other);
    }
    let mut text = String::new();
    gitdir.take(MAX_GITDIR_BYTES).read_to_string(&mut text)?;
    if !is_it(text.trim()) {
        return Ok(Removed::Other);
    }
    if entry.entry(OsStr::new("locked"))?.is_some() {
        return Ok(Removed::Locked);
    }
    entries.remove_all(name)?;
    Ok(Removed::Yes)
}

#[cfg(not(unix))]
pub(crate) fn remove(
    entries: &Path,
    name: &OsStr,
    is_it: impl FnOnce(&str) -> bool,
) -> io::Result<Removed> {
    let entry = entries.join(name);
    if !is_it(std::fs::read_to_string(entry.join("gitdir"))?.trim()) {
        return Ok(Removed::Other);
    }
    if entry.join("locked").exists() {
        return Ok(Removed::Locked);
    }
    std::fs::remove_dir_all(&entry)?;
    Ok(Removed::Yes)
}

#[cfg(all(test, unix))]
#[path = "admin_entry_tests.rs"]
mod tests;
