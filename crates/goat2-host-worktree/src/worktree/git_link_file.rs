//! Reading the small files that name a git folder: `.git` of a linked worktree and `commondir`.

use std::io::{Error, ErrorKind, Result};
use std::path::Path;

use super::git_admin_guard::{MAX_ADMIN_POINTER_BYTES, read_regular_admin_file};

/// The text of a `.git` or `commondir` file. The repository's owner decides what is there, so only a
/// regular file of a sane size is read non-blockingly (`O_RDONLY | O_NONBLOCK | O_NOCTTY`) after
/// rejecting `/proc` and `/dev/fd` symlink chains.
pub(crate) fn read(path: &Path) -> Result<String> {
    read_regular_admin_file(path, MAX_ADMIN_POINTER_BYTES)?
        .ok_or_else(|| Error::new(ErrorKind::NotFound, "git link file not found"))
}
