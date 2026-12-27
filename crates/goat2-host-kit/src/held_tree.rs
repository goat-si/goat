//! A folder in which GOAT changes or removes whatever an agent named, however deep.
//!
//! The agent can swap any folder in it for a link, and a folder can have several paths: a second mount has one, and macOS shows
//! the home folder below `/System/Volumes/Data` as well. So GOAT follows no link here and knows the closed folders by their
//! identity. Those are what the fence guards and every folder above it, because emptying one of these would reach it too.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::io;
use std::ops::Deref;
use std::path::Path;
use std::sync::Arc;

use crate::anchored::{EntryKind, HeldFolder, PlaceId};

/// Each level holds a descriptor.
const DEEPEST: usize = 64;

#[derive(Debug)]
pub struct HeldTree {
    folder: HeldFolder,
    /// Empty while no fence is installed.
    closed: Arc<HashSet<PlaceId>>,
}

/// Everything that stays in this one folder.
impl Deref for HeldTree {
    type Target = HeldFolder;

    fn deref(&self) -> &HeldFolder {
        &self.folder
    }
}

impl HeldTree {
    /// The folder at an absolute path, for work while no fence is installed.
    pub fn at(path: &Path) -> io::Result<Self> {
        Self::new(HeldFolder::at(path)?, Arc::default())
    }

    /// Fails when `folder` is one of the `closed` ones.
    pub fn new(folder: HeldFolder, closed: Arc<HashSet<PlaceId>>) -> io::Result<Self> {
        if !closed.is_empty() && closed.contains(&folder.id()?) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "while the Vault fence is on, GOAT changes nothing in a folder that holds something agents cannot change",
            ));
        }
        Ok(Self { folder, closed })
    }

    /// The folder `name` in this one. Fails when it is a link or closed.
    pub fn child(&self, name: &OsStr) -> io::Result<Self> {
        Self::new(self.folder.child(name)?, self.closed.clone())
    }

    /// Remove `name` with everything in it. Links are removed, never followed.
    pub fn remove_all(&self, name: &OsStr) -> io::Result<()> {
        self.remove_below(name, 0)
    }

    /// What somebody else removes meanwhile is gone too.
    fn remove_below(&self, name: &OsStr, depth: usize) -> io::Result<()> {
        match self.try_remove_below(name, depth) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
            removed => removed,
        }
    }

    fn try_remove_below(&self, name: &OsStr, depth: usize) -> io::Result<()> {
        match self.entry(name)?.map(|entry| entry.kind) {
            None => return Ok(()),
            Some(EntryKind::Folder) if depth < DEEPEST => {}
            Some(EntryKind::Folder) => return Err(io::Error::other("too many folders in folders")),
            Some(_) => return self.remove(name),
        }
        let folder = self.child(name)?;
        for inner in folder.names()? {
            folder.remove_below(&inner, depth + 1)?;
        }
        self.remove_empty(name)
    }
}

#[cfg(test)]
#[path = "held_tree_tests.rs"]
mod tests;
