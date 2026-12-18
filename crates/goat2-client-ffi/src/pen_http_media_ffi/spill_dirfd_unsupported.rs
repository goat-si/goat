//! Explicit fail-closed `DirFd` stub for non-Unix platforms (OPT-15 requires Unix descriptor pinning).

#![cfg(not(unix))]

use std::fs::File;
use std::path::Path;

use super::spill_dirfd::FileIdentity;
use super::spill_types::MediaSpillError;

#[derive(Debug)]
pub struct DirFd;

pub struct DirLockGuard;

fn unsupported() -> MediaSpillError {
    MediaSpillError::InvalidConfig {
        reason: "OPT-15 descriptor-pinned media spill requires a Unix platform".into(),
    }
}

impl DirFd {
    pub fn open_fs_root() -> Result<Self, MediaSpillError> {
        Err(unsupported())
    }
    pub fn open_dir_at(&self, _name: &str) -> Result<Self, MediaSpillError> {
        Err(unsupported())
    }
    pub fn mkdir_and_open_dir_at(&self, _name: &str) -> Result<Self, MediaSpillError> {
        Err(unsupported())
    }
    pub fn dir_identity(&self) -> Result<FileIdentity, MediaSpillError> {
        Err(unsupported())
    }
    pub fn verify_owner_only_dir(&self) -> Result<(), MediaSpillError> {
        Err(unsupported())
    }
    pub fn lock_exclusive(&self) -> Result<DirLockGuard, MediaSpillError> {
        Err(unsupported())
    }
    pub fn lock_shared(&self) -> Result<DirLockGuard, MediaSpillError> {
        Err(unsupported())
    }
    pub fn link_at_exclusive(
        &self,
        _old_name: &str,
        _dest_dir: &DirFd,
        _new_name: &str,
    ) -> Result<bool, MediaSpillError> {
        Err(unsupported())
    }
    pub fn create_exclusive_rw_file_at(
        &self,
        _name: &str,
    ) -> Result<Option<(File, FileIdentity)>, MediaSpillError> {
        Err(unsupported())
    }
    pub fn open_readonly_file_at(
        &self,
        _name: &str,
    ) -> Result<(File, u64, FileIdentity), MediaSpillError> {
        Err(unsupported())
    }
    pub fn verify_publish_slot(&self, _name: &str) -> Result<(), MediaSpillError> {
        Err(unsupported())
    }
    pub fn open_verified_entry(
        &self,
        _name: &str,
        _expected: FileIdentity,
    ) -> Result<(File, u64), MediaSpillError> {
        Err(unsupported())
    }
    pub fn rename_at(
        &self,
        _old_name: &str,
        _dest_dir: &DirFd,
        _new_name: &str,
    ) -> Result<(), MediaSpillError> {
        Err(unsupported())
    }
    pub fn unlink_entry(&self, _name: &str) {}
    pub fn unlink_if_identity_matches(&self, _name: &str, _expected: FileIdentity) {}
}

pub fn seal_staged_file(_file: &File) -> Result<(FileIdentity, u64), MediaSpillError> {
    Err(unsupported())
}

pub fn verify_sealed_fd(_file: &File) -> Result<(FileIdentity, u64), MediaSpillError> {
    Err(unsupported())
}

pub fn verify_absolute_dir_identity(
    _path: &Path,
    _expected: FileIdentity,
) -> Result<(), MediaSpillError> {
    Err(unsupported())
}

pub fn verify_absolute_path_identity(
    _path: &Path,
    _expected: FileIdentity,
) -> Result<(), MediaSpillError> {
    Err(unsupported())
}
