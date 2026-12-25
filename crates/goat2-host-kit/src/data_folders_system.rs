//! Refusing folders in which a name does not stand for a file of its own.
//!
//! `/dev/fd/<n>` opens what the host has open under that number, and `/proc/<pid>` shows the environment, memory
//! and open files of other processes. Reading there would go around every other check, because what is opened
//! does not lie in the folder its name is in. An agent has no work in these folders, so they are refused whole.
//!
//! They are recognised by where they are and by the type of their file system. Neither is enough: a second
//! `/proc` can be mounted anywhere, and `/dev` on Linux has the type of an ordinary folder in memory.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs::File;
use std::io;

use super::{Checked, FolderRefusal, child};
use crate::anchored::{Entry, HeldFolder, PlaceId, is_on_system_files, system_folders};

/// The system folders at one moment. By default nothing is refused, which is right only when nothing is guarded.
#[derive(Debug, Clone, Default)]
pub(super) struct SystemFolders(pub(super) Option<HashSet<PlaceId>>);

impl SystemFolders {
    pub(super) fn look() -> io::Result<Self> {
        Ok(Self(Some(system_folders()?)))
    }

    /// The folder `name` in `folder`. Refused when it is a system folder, or not what its name stands for.
    pub(super) fn step(&self, folder: &HeldFolder, name: &OsStr) -> Checked<HeldFolder> {
        let next = child(folder, name)?;
        if self.0.is_none() {
            return Ok(next);
        }
        let id = next.id()?;
        self.check_folder(&next, std::slice::from_ref(&id))?;
        // Looked at after the opening, because that is what mounts a folder that is mounted on demand.
        if folder.entry(name)?.is_none_or(|entry| entry.id != id) {
            return Err(FolderRefusal::Changed);
        }
        Ok(next)
    }

    /// Refuse `folder` when one of `levels`, which are the folder and folders above it, is a system folder.
    pub(super) fn check_folder(&self, folder: &HeldFolder, levels: &[PlaceId]) -> Checked<()> {
        let Some(system) = &self.0 else {
            return Ok(());
        };
        if levels.iter().any(|id| system.contains(id)) || folder.is_on_system_files()? {
            return Err(FolderRefusal::SystemFolder);
        }
        Ok(())
    }

    /// Refuse a file that was opened when it is not the one that was found as `entry`.
    pub(super) fn check_file(&self, file: &File, entry: &Entry) -> Checked<()> {
        if self.0.is_none() {
            return Ok(());
        }
        // A single file of a system folder can be mounted over a file in an ordinary one.
        if is_on_system_files(file)? {
            return Err(FolderRefusal::SystemFolder);
        }
        if PlaceId::of_file(file)? != entry.id {
            return Err(FolderRefusal::Changed);
        }
        Ok(())
    }
}
