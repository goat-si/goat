//! Which project a folder is, when it may be a linked git worktree of it.

use std::fs;
use std::path::{Path, PathBuf};

use super::super::safe_fs::{read_bounded_regular_file, real_within};

/// A .git file and the files of a worktree's record hold one path.
const MAX_LINK_BYTES: usize = 8 * 1024;

/// The real path of a folder, or of the same folder in the main checkout when it lies in a linked
/// worktree. The record in the main repository must name the worktree back: a workspace writes its own
/// .git file, so the file alone could claim any project.
pub(super) fn project_of(folder: &Path) -> PathBuf {
    let real = fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf());
    main_checkout(&real).unwrap_or(real)
}

fn main_checkout(real: &Path) -> Option<PathBuf> {
    let mut parents = real.ancestors();
    let top = parents.find(|dir| dir.join(".git").symlink_metadata().is_ok())?;
    let link = top.join(".git");
    let record = read_path(&link)?;
    let record = fs::canonicalize(top.join(record.strip_prefix("gitdir:")?.trim())).ok()?;
    let common = read_path(&record.join("commondir"))?;
    let common = fs::canonicalize(record.join(common.trim())).ok()?;
    real_within(&record, &common.join("worktrees"))?;
    let back = read_path(&record.join("gitdir"))?;
    if fs::canonicalize(record.join(back.trim())).ok()? != fs::canonicalize(&link).ok()? {
        return None;
    }
    // A bare repository has no main checkout.
    if common.file_name()? != ".git" {
        return None;
    }
    let main = common.parent()?.join(real.strip_prefix(top).ok()?);
    fs::canonicalize(main).ok()
}

fn read_path(file: &Path) -> Option<String> {
    let read = read_bounded_regular_file(file, MAX_LINK_BYTES).ok()?;
    (!read.truncated).then(|| String::from_utf8(read.bytes).ok())?
}
