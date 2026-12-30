//! Read-only non-Unix breakdown. Reject symlinks and reparse points and refuse cleanup.

use std::borrow::Cow;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::scan::{ChildStat, ScanBackend, StatError};
use super::{CleanupItemReport, CleanupOutcome, CleanupScope, is_symlink_or_reparse};

pub(super) struct FallbackBackend;

impl ScanBackend for FallbackBackend {
    type Boundary = ();
    type Dir = PathBuf;
    type EntryName = OsString;
    type DirId = ();

    fn open_root(path: &Path) -> Result<(Self::Dir, Self::Boundary, PathBuf), StatError> {
        let meta = fs::symlink_metadata(path).map_err(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                StatError::Missing
            } else {
                StatError::Other
            }
        })?;
        if is_symlink_or_reparse(&meta) {
            return Err(StatError::Symlink);
        }
        if !meta.is_dir() {
            return Err(StatError::Other);
        }
        let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        Ok((canonical.clone(), (), canonical))
    }

    fn read_dir(dir: &Self::Dir) -> Result<Vec<Self::EntryName>, StatError> {
        let rd = fs::read_dir(dir).map_err(|_| StatError::Other)?;
        Ok(rd.flatten().map(|entry| entry.file_name()).collect())
    }

    fn entry_name_lossy(name: &Self::EntryName) -> Cow<'_, str> {
        name.to_string_lossy()
    }

    fn make_entry_name(name: &str) -> Option<Self::EntryName> {
        Some(OsString::from(name))
    }

    fn stat_child(
        parent: &Self::Dir,
        name: &Self::EntryName,
        _boundary: &Self::Boundary,
    ) -> Result<ChildStat<Self::DirId>, StatError> {
        let meta = fs::symlink_metadata(parent.join(name)).map_err(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                StatError::Missing
            } else {
                StatError::Other
            }
        })?;
        if is_symlink_or_reparse(&meta) {
            Ok(ChildStat::Symlink)
        } else if meta.is_file() {
            Ok(ChildStat::File(meta.len()))
        } else if meta.is_dir() {
            Ok(ChildStat::Dir(()))
        } else {
            Ok(ChildStat::Other)
        }
    }

    fn open_child_dir(
        parent: &Self::Dir,
        name: &Self::EntryName,
        _expected_id: Self::DirId,
        _boundary: &Self::Boundary,
    ) -> Result<Self::Dir, StatError> {
        Ok(parent.join(name))
    }
}

pub(super) fn cleanup_target(scope: CleanupScope, rel_display: &str) -> CleanupItemReport {
    CleanupItemReport {
        scope,
        relative_path: rel_display.to_owned(),
        outcome: CleanupOutcome::RefusedUnsupportedPlatform,
        reason: "dirfd-confined TOCTOU-safe bounded cleanup is only supported on Unix platforms"
            .to_owned(),
        bytes: 0,
        removed_files: 0,
        removed_dirs: 0,
    }
}
