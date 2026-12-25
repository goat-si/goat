//! Listing a folder for a fenced agent, and what a walk through a tree has to leave out.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::{
    Access, Checked, CheckedRoot, DataFolderGuard, FolderRefusal, FreeName, Guarded, Known, Place,
    WORK_FOLDERS, is_missing,
};
use crate::anchored::{EntryKind, PlaceId, SYSTEM_FOLDERS, plain_names};

/// A name in a listed folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedEntry {
    pub name: OsString,
    /// A link is named as one. Where it leads was not looked at, and the guard does not follow it.
    pub kind: EntryKind,
}

impl DataFolderGuard {
    /// List the folder `relative` below `root`, which can be empty for the root itself. The rules for the two are those of
    /// [Self::open_checked]. Data folders and system folders are not among the entries.
    pub fn list_checked(&self, root: &Path, relative: &Path) -> Checked<Vec<ListedEntry>> {
        self.list_in(&self.hold_root(root)?, relative)
    }

    /// [Self::list_checked] below a root that is still held from its check.
    pub fn list_in(&self, root: &CheckedRoot, relative: &Path) -> Checked<Vec<ListedEntry>> {
        let steps = plain_names(relative).ok_or(FolderRefusal::BadPath)?;
        let known = self.look()?;
        known.check_folder(root, &root.folder, Access::Read)?;
        let mut folder = Arc::clone(&root.folder);
        for step in &steps {
            let next = known.system.step(&folder, step)?;
            known.check_step(&next.id()?, Access::Read)?;
            folder = Arc::new(next);
        }
        let names = folder.names()?;
        // After the names were read, so that a data folder made in between is known.
        let known = self.look()?;
        known.check_folder(root, &folder, Access::Read)?;
        let mut entries = Vec::with_capacity(names.len());
        for name in names {
            // None when it was removed in between.
            let Some(entry) = folder.entry(&name)? else {
                continue;
            };
            if !known.hides(&entry.id) {
                let kind = entry.kind;
                entries.push(ListedEntry { name, kind });
            }
        }
        Ok(entries)
    }

    /// What a walk through the tree at `root` must leave out.
    pub fn skip_list(&self, root: &CheckedRoot) -> Checked<SkipList> {
        let known = self.look()?;
        known.check_folder(root, &root.folder, Access::Read)?;
        let id = root.folder.id()?;
        let mut paths = Vec::new();
        let data = (self.folders.required.iter()).chain(&self.folders.optional);
        for folder in data {
            paths.extend(below(folder, &id)?);
            for (name, _) in WORK_FOLDERS {
                // A link to another disk. In the data folder itself it is left out with that folder.
                paths.extend(below(&folder.join(name), &id)?);
            }
        }
        if known.system.0.is_some() {
            for folder in SYSTEM_FOLDERS {
                paths.extend(below(Path::new(folder), &id)?);
            }
        }
        paths.sort();
        let mut kept: Vec<PathBuf> = Vec::new();
        for path in paths {
            if !kept.iter().any(|above| path.starts_with(above)) {
                kept.push(path);
            }
        }
        Ok(SkipList {
            known,
            is_work: root.is_work,
            paths: kept,
        })
    }
}

/// Where `path` really lies below the folder `root`, also when only its name is free. None when it lies elsewhere.
fn below(path: &Path, root: &PlaceId) -> io::Result<Option<PathBuf>> {
    let real = match std::fs::canonicalize(path) {
        Err(err) if is_missing(&err) => {
            let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
                return Ok(None);
            };
            match std::fs::canonicalize(parent) {
                Err(err) if is_missing(&err) => return Ok(None),
                parent => parent?.join(name),
            }
        }
        real => real?,
    };
    // Compared by what they are, because the root can be given under another name.
    for above in real.ancestors().skip(1) {
        if PlaceId::of(above)? == *root {
            return Ok(real.strip_prefix(above).ok().map(Path::to_path_buf));
        }
    }
    Ok(None)
}

/// Folders that a walk through a tree must not enter, for callers that walk by path.
///
/// It keeps a walk out of what is hidden, and is no check of what the walk finds: an agent can swap a folder for a link
/// between the question and the next step. So what is found is opened through the guard, or the program that walks runs
/// behind the fence.
#[derive(Debug, Clone)]
pub struct SkipList {
    known: Known,
    is_work: bool,
    paths: Vec<PathBuf>,
}

impl SkipList {
    /// The hidden folders below the root as paths from it, for a program that takes a list of folders to leave out. A
    /// folder that was moved, or that has a second mount, has other names too, and only [Self::skips] knows those.
    pub fn paths(&self) -> &[PathBuf] {
        &self.paths
    }

    /// Whether the walk must leave out `entry`, a full path in a folder that the walk entered. Ask it for every entry,
    /// before anything else is done with it. True as well when that cannot be found out, and for a link that leads to
    /// something hidden.
    pub fn skips(&self, entry: &Path) -> bool {
        self.is_hidden(entry).unwrap_or(true)
    }

    fn is_hidden(&self, entry: &Path) -> io::Result<bool> {
        let is_link = match entry.symlink_metadata() {
            Err(err) if is_missing(&err) => return Ok(false),
            meta => meta?.is_symlink(),
        };
        if !is_link {
            return Ok(self.known.hides(&PlaceId::of(entry)?) || self.has_hidden_name(entry)?);
        }
        let real = match std::fs::canonicalize(entry) {
            Err(err) if is_missing(&err) => return Ok(false),
            real => real?,
        };
        let levels: Vec<PlaceId> = (real.ancestors())
            .map(PlaceId::of)
            .collect::<io::Result<_>>()?;
        let is_private = match self.known.place(&levels) {
            Place::Outside => false,
            Place::Work => !self.is_work,
            Place::Private => true,
        };
        Ok(is_private || levels.iter().any(|id| self.known.is_system(id)))
    }

    /// Whether it is a data folder that did not exist when the list was made.
    fn has_hidden_name(&self, entry: &Path) -> io::Result<bool> {
        let mut data = (self.known.free.iter())
            .filter(|(_, guarded)| matches!(guarded, Guarded::Data))
            .peekable();
        let (Some(parent), Some(name), Some(_)) = (entry.parent(), entry.file_name(), data.peek())
        else {
            return Ok(false);
        };
        let entry = FreeName::new(PlaceId::of(parent)?, name);
        Ok(data.any(|(free, _)| *free == entry))
    }
}

impl Known {
    fn is_system(&self, id: &PlaceId) -> bool {
        self.system.0.as_ref().is_some_and(|all| all.contains(id))
    }

    /// Whether an entry of a folder that is not hidden is hidden itself.
    fn hides(&self, id: &PlaceId) -> bool {
        self.check_step(id, Access::Read).is_err() || self.is_system(id)
    }
}
