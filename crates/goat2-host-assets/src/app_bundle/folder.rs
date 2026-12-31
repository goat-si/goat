//! An app in a folder on this machine. Every step goes from a folder that is held open, so neither a link that lies
//! there nor one that is put there meanwhile leads the reader out of it.

use std::ffi::OsStr;
use std::io::{self, Read as _};
use std::path::Path;

use goat2_contracts::goat_app::{GOAT_APP_MANIFEST_FILE, GoatAppInvalid, GoatAppOrigin};
use goat2_engine_api::verbatim::plain_path;
use goat2_host_kit::anchored::{EntryKind, HeldFolder};
use goat2_host_store::apps::AppFile;

use super::collect::{MAX_ENTRIES, Place, Unpacked, collect, invalid};
use crate::files::file_io::is_network_path;

/// No path of an app is longer, so nothing below a longer one belongs to it.
const MAX_PATH_BYTES: usize = 256;
/// As many as a system follows.
const MAX_LINKS: u32 = 40;

fn unreadable(error: io::Error) -> GoatAppInvalid {
    invalid(format!("the folder cannot be read: {}", error.kind()))
}

fn elsewhere() -> GoatAppInvalid {
    invalid("path must be the absolute path of a folder on this machine")
}

/// Whether a link on the way to `path` leads to another computer. It is read here, not followed, and so is one on the way
/// to it: that is why the walk starts at the root.
fn leads_away(path: &Path, links: &mut u32) -> bool {
    let way: Vec<_> = path.ancestors().collect();
    way.into_iter().rev().any(|at| {
        let Ok(to) = std::fs::read_link(at) else {
            return false;
        };
        *links += 1;
        let to = at.parent().unwrap_or(at).join(to);
        *links > MAX_LINKS || is_network_path(&to) || leads_away(&to, links)
    })
}

/// `path` when it is absolute and on this machine. On Windows one of another computer would send this person's sign-in
/// there.
fn here(path: &str) -> Result<&Path, GoatAppInvalid> {
    let path = Path::new(path);
    if !path.is_absolute() || is_network_path(path) || leads_away(path, &mut 0) {
        return Err(elsewhere());
    }
    Ok(path)
}

/// The app in the folder at the absolute `path`, and where that folder really is.
pub fn read_folder(path: &str) -> Result<(GoatAppOrigin, Unpacked), GoatAppInvalid> {
    let real = std::fs::canonicalize(here(path)?).map_err(unreadable)?;
    // A drive letter can stand for a folder of another computer.
    if is_network_path(&real) {
        return Err(elsewhere());
    }
    let root = HeldFolder::at(&real).map_err(unreadable)?;
    let real = plain_path(&real).to_str().map(str::to_owned);
    let path = real.ok_or_else(|| invalid("the path of the folder is not UTF-8 text"))?;
    Ok((GoatAppOrigin::Folder { path }, collect(&mut Folder(root))?))
}

/// Writes the code of an app into the folder at the absolute `path`, which this makes. One that is there already stays
/// as it is, and one that could not be filled is taken away again.
pub fn write_folder(
    path: &str,
    manifest_text: &str,
    files: &[AppFile],
) -> Result<(), GoatAppInvalid> {
    let unwritten = |e: io::Error| invalid(format!("the folder was not written: {}", e.kind()));
    let root = here(path)?;
    std::fs::create_dir(root).map_err(unwritten)?;
    let manifest = (GOAT_APP_MANIFEST_FILE, manifest_text.as_bytes());
    let files = files.iter().map(|file| (file.path.as_str(), &*file.bytes));
    let written = std::iter::once(manifest)
        .chain(files)
        .try_for_each(|(path, bytes)| {
            let to = root.join(path);
            std::fs::create_dir_all(to.parent().unwrap_or(root))?;
            std::fs::write(to, bytes)
        });
    written.map_err(|error| {
        let _ = std::fs::remove_dir_all(root);
        unwritten(error)
    })
}

struct Folder(HeldFolder);

impl Place for Folder {
    fn names(&mut self, folders: &[String]) -> Result<Vec<String>, GoatAppInvalid> {
        let mut walk = Walk {
            folders,
            seen: 0,
            files: Vec::new(),
        };
        if !folders.is_empty() {
            walk.folder(&self.0, "")?;
        }
        walk.files.sort();
        Ok(walk.files)
    }

    fn read(&mut self, path: &str, most: u64) -> Result<Vec<u8>, GoatAppInvalid> {
        let (folders, name) = path.rsplit_once('/').unwrap_or(("", path));
        let mut held = None;
        for folder in folders.split('/').filter(|folder| !folder.is_empty()) {
            let inner = (held.as_ref().unwrap_or(&self.0)).child(OsStr::new(folder));
            held = Some(inner.map_err(unreadable)?);
        }
        let (folder, name) = (held.as_ref().unwrap_or(&self.0), OsStr::new(name));
        // Looked at first, because opening a device can already do something.
        match folder
            .entry(name)
            .map_err(unreadable)?
            .map(|entry| entry.kind)
        {
            Some(EntryKind::File) => {}
            Some(EntryKind::Link) => {
                return Err(invalid(format!(
                    "{path} is a link, and an app may not hold links"
                )));
            }
            _ => return Err(invalid(format!("{path} is not a regular file"))),
        }
        let file = folder.open_file(name).map_err(unreadable)?;
        if !file.metadata().map_err(unreadable)?.is_file() {
            return Err(invalid(format!("{path} is not a regular file")));
        }
        let mut bytes = Vec::new();
        let read = file.take(most + 1).read_to_end(&mut bytes);
        read.map_err(unreadable)?;
        if bytes.len() as u64 > most {
            return Err(invalid("the app is larger than its limit"));
        }
        Ok(bytes)
    }
}

struct Walk<'a> {
    folders: &'a [String],
    seen: usize,
    files: Vec<String>,
}

impl Walk<'_> {
    /// `path` is empty or ends in `/`.
    fn folder(&mut self, held: &HeldFolder, path: &str) -> Result<(), GoatAppInvalid> {
        for name in held.names().map_err(unreadable)? {
            self.seen += 1;
            if self.seen > MAX_ENTRIES {
                return Err(invalid("the folder has too many files"));
            }
            // `.git`, `.env` and everything else that is hidden is no part of an app.
            let Some(name) = name.to_str().filter(|name| !name.starts_with('.')) else {
                continue;
            };
            let entry = held.entry(OsStr::new(name)).map_err(unreadable)?;
            let of_app = |inner: &str| self.folders.iter().any(|folder| inner.starts_with(folder));
            if entry.is_some_and(|entry| entry.kind == EntryKind::Folder) {
                let inner = format!("{path}{name}/");
                let leads = self.folders.iter().any(|folder| folder.starts_with(&inner));
                if inner.len() < MAX_PATH_BYTES && (leads || of_app(&inner)) {
                    let held = held.child(OsStr::new(name)).map_err(unreadable)?;
                    self.folder(&held, &inner)?;
                }
            } else if of_app(path) {
                self.files.push(format!("{path}{name}"));
            }
        }
        Ok(())
    }
}

#[cfg(all(test, unix))]
#[path = "folder_tests.rs"]
mod tests;
