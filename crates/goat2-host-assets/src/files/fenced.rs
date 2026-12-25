//! Listing and searching a work folder for an agent behind the Vault fence.
//!
//! Every folder is listed, and every file opened, by the guard of goat2-host-kit, so what the fence hides is left out and
//! never opened. What an entry looks like, and the ignore answers of git, are those of [super::list].

use std::ffi::OsStr;
use std::path::Path;

use goat2_contracts::{WorkspaceEntry, WorkspaceEntryKind, WorkspaceListing};
use goat2_host_kit::anchored::EntryKind;
use goat2_host_kit::data_folders::FolderRefusal;
use goat2_host_kit::fenced_files::FencedFolder;

use super::file_io::{InternalGuard, is_git_metadata_name};
use super::ignore_rules::IgnoreCache;
use super::list::{Folder, labelled};
use super::paths::{is_same_or_inside, resolve_within_root};
use super::policy::{self, AccessPurpose};

const PURPOSE: AccessPurpose = AccessPurpose::WorkspaceConfined;

/// One folder of the work folder, `requested` as the agent wrote it, with links in it followed.
pub fn list(
    cache: &IgnoreCache,
    work: &FencedFolder,
    requested: &str,
) -> Result<WorkspaceListing, FolderRefusal> {
    let relative = match requested {
        "" => String::new(),
        _ => {
            resolve_within_root(work.path(), requested)
                .ok_or(FolderRefusal::BadPath)?
                .1
        }
    };
    let real = (work.resolve(Path::new(&relative))?).ok_or(FolderRefusal::BadPath)?;
    if has_git_name(&real) || has_git_name(Path::new(&relative)) {
        return Err(FolderRefusal::BadPath);
    }
    let own = InternalGuard::new(None).map_err(|_| FolderRefusal::BadPath)?;
    let mut children = work.list(&real)?;
    children.sort_by(|a, b| a.name.cmp(&b.name));
    let mut entries = Vec::with_capacity(children.len());
    for child in children {
        let name = child.name.to_string_lossy().into_owned();
        let below = real.join(&child.name);
        if is_git_metadata_name(&name) {
            continue;
        }
        // The names of credential files are left out as in every listing for an agent.
        let is_listed = || !own.blocks_entry_for(&work.path().join(&below), PURPOSE, None);
        let kind = match child.kind {
            EntryKind::Folder if is_listed() => WorkspaceEntryKind::Directory,
            EntryKind::File if is_listed() => WorkspaceEntryKind::File,
            EntryKind::Link => match link_kind(work, &relative, &below) {
                Some(kind) => kind,
                None => continue,
            },
            _ => continue,
        };
        let path = match relative.as_str() {
            "" => name.clone(),
            above => format!("{above}/{name}"),
        };
        let entry = WorkspaceEntry {
            path,
            kind,
            ignored: None,
        };
        entries.push((entry, name, child.kind == EntryKind::Folder));
    }
    let folder = Folder {
        root: work.path().to_path_buf(),
        real_root: work.path().to_path_buf(),
        directory: work.path().join(&real),
        entry_prefix: relative.clone(),
        relative,
        is_host_outside: false,
    };
    Ok(labelled(cache, &folder, entries))
}

fn has_git_name(path: &Path) -> bool {
    path.iter()
        .any(|name| is_git_metadata_name(&name.to_string_lossy()))
}

/// What the link at `link` leads to, when that is in the work folder and not hidden. None for a folder that holds the
/// listed one, so that a walk ends.
fn link_kind(work: &FencedFolder, listed: &str, link: &Path) -> Option<WorkspaceEntryKind> {
    let target = work.resolve(link).ok()??;
    if has_git_name(&target) || policy::is_sensitive_path(&work.path().join(&target), PURPOSE) {
        return None;
    }
    // Asked of the guard too, because a name on the way can have changed since it was resolved.
    let name = target.file_name()?;
    let entries = (work.list(target.parent().unwrap_or(Path::new("")))).ok()?;
    let entry = entries
        .into_iter()
        .find(|entry| entry.name.as_os_str() == OsStr::new(name))?;
    match entry.kind {
        EntryKind::File => Some(WorkspaceEntryKind::File),
        EntryKind::Folder => {
            let mut above = Path::new(listed).ancestors();
            let holds = above.any(|folder| {
                (work.resolve(folder).ok().flatten())
                    .is_none_or(|folder| is_same_or_inside(&target, &folder))
            });
            (!holds).then_some(WorkspaceEntryKind::Directory)
        }
        EntryKind::Link | EntryKind::Other => None,
    }
}

#[cfg(all(test, unix))]
#[path = "fenced_tests.rs"]
mod tests;
