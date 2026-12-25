//! What the links in an account's home lead to.
//!
//! A fence keeps a folder as it is, with the links in it. The file at the other end of a link lies elsewhere, for example in
//! a folder with a person's dotfiles, and needs protection of its own.

use std::collections::BTreeSet;
use std::io;
use std::path::{Component, Path, PathBuf};

/// Most entries looked at for one account. Plugins and skills are far below it.
const MAX_ENTRIES: usize = 100_000;

const TOO_MANY: &str = "its home folder holds too many files to look for links in it";
const UNREADABLE: &str = "GOAT cannot read all of its home folder";
#[cfg(unix)]
const SECOND_NAME: &str =
    "a file in its home folder has a second name elsewhere, under which agents could change it";

/// What the links in `homes` lead to outside of these folders, also through further links. Something that is not there is
/// listed too, because an agent could make it.
///
/// `data` are names directly in a home that hold only what the program itself writes, such as old sessions. Nobody looks into
/// those, because they can hold very many files. An error is a reason for a person and names no path.
pub fn leads_to(homes: &[PathBuf], data: &[&str]) -> Result<Vec<PathBuf>, &'static str> {
    let mut own = Vec::new();
    for home in homes {
        match std::fs::canonicalize(home) {
            Ok(real) => own.push(real),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(_) => return Err(UNREADABLE),
        }
    }
    let mut out = BTreeSet::new();
    let mut seen: BTreeSet<PathBuf> = own.iter().cloned().collect();
    let mut folders: Vec<PathBuf> = own.clone();
    let mut left = MAX_ENTRIES;
    while let Some(folder) = folders.pop() {
        // A home can be a single file, and so can the end of a link.
        if !folder.is_dir() {
            check_names(&folder.symlink_metadata().map_err(|_| UNREADABLE)?)?;
            continue;
        }
        let is_home = own.contains(&folder);
        for entry in std::fs::read_dir(&folder).map_err(|_| UNREADABLE)? {
            left = left.checked_sub(1).ok_or(TOO_MANY)?;
            let entry = entry.map_err(|_| UNREADABLE)?;
            let path = entry.path();
            let meta = match path.symlink_metadata() {
                Ok(meta) => meta,
                // The program made it for a moment and took it away again.
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(_) => return Err(UNREADABLE),
            };
            let is_data = is_home && data.iter().any(|name| entry.file_name() == *name);
            if meta.is_symlink() {
                let target = target_of(&path).map_err(|_| UNREADABLE)?;
                if own.iter().any(|home| target.starts_with(home)) {
                    // Another link there can lead out again.
                    match std::fs::canonicalize(&path) {
                        Ok(real) if own.iter().any(|home| real.starts_with(home)) => {}
                        Ok(real) => {
                            out.insert(real.clone());
                            if !is_data && seen.insert(real.clone()) {
                                folders.push(real);
                            }
                        }
                        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                        Err(_) => return Err(UNREADABLE),
                    }
                    continue;
                }
                if let Ok(real) = std::fs::canonicalize(&target)
                    && !is_data
                    && seen.insert(real.clone())
                {
                    folders.push(real);
                }
                out.insert(target);
            } else if is_data {
                continue;
            } else if meta.is_dir() {
                if seen.insert(path.clone()) {
                    folders.push(path);
                }
            } else {
                check_names(&meta)?;
            }
        }
    }
    Ok(out.into_iter().collect())
}

/// Where a link leads, without `..` on the way when that part exists. Links behind it stay in the path, so that whoever
/// protects it protects those too.
fn target_of(link: &Path) -> io::Result<PathBuf> {
    let folder = link.parent().unwrap_or(Path::new("/"));
    let target = folder.join(std::fs::read_link(link)?);
    if !target.components().any(|part| part == Component::ParentDir) {
        return Ok(target);
    }
    let last = target.components().next_back();
    let (Some(Component::Normal(name)), Some(above)) = (last, target.parent()) else {
        return std::fs::canonicalize(&target);
    };
    match std::fs::canonicalize(above) {
        Ok(above) => Ok(above.join(name)),
        // It stays a path that nothing can protect, and is refused later.
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(target),
        Err(error) => Err(error),
    }
}

fn check_names(meta: &std::fs::Metadata) -> Result<(), &'static str> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.is_file() && meta.nlink() > 1 {
            return Err(SECOND_NAME);
        }
    }
    let _ = meta;
    Ok(())
}

#[cfg(all(test, unix))]
#[path = "links_tests.rs"]
mod tests;
