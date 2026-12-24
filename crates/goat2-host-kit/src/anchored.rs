//! Opening, making and publishing files relative to a folder that is held open, without following links.
//!
//! A path that was checked can lead elsewhere a moment later, because any folder on it can be swapped for a
//! link. So nothing here opens a path twice. [HeldFolder] is an open folder, and every step from it takes one
//! plain name. What a held folder is, and where it lies, is asked of the open folder itself.
//!
//! Unix does this with the `*at` calls. Windows has none, so a held folder there cannot be renamed or removed
//! while it is held, and the real path of everything opened in it is checked again.

use std::ffi::{OsStr, OsString};
use std::path::{Component, Path};

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::{HeldFolder, PlaceId, SYSTEM_FOLDERS, Stamp, is_on_system_files, system_folders};
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::{HeldFolder, PlaceId, SYSTEM_FOLDERS, Stamp, is_on_system_files, system_folders};

/// What a name in a folder stands for, without following a link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Folder,
    Link,
    Other,
}

/// A name in a held folder, looked at without following a link.
#[derive(Debug, Clone)]
pub struct Entry {
    pub kind: EntryKind,
    pub id: PlaceId,
    pub stamp: Stamp,
}

/// The names of `relative` when it is a path of plain names, which cannot lead out of a folder. Empty for `.`.
pub fn plain_names(relative: &Path) -> Option<Vec<OsString>> {
    let mut names = Vec::new();
    for component in relative.components() {
        match component {
            Component::CurDir => {}
            Component::Normal(name) if is_plain_name(name, cfg!(windows)) => {
                names.push(name.to_os_string());
            }
            _ => return None,
        }
    }
    Some(names)
}

/// Windows gives some characters in a name a meaning of their own: a colon opens another stream of a file,
/// and dots or spaces at the end are dropped.
fn is_plain_name(name: &OsStr, windows: bool) -> bool {
    let bytes = name.as_encoded_bytes();
    let has_nul = bytes.contains(&0);
    let windows_rules = || {
        !bytes
            .iter()
            .any(|byte| *byte < 0x20 || br#"<>:"/\|?*"#.contains(byte))
            && !bytes.ends_with(b".")
            && !bytes.ends_with(b" ")
    };
    !bytes.is_empty() && !has_nul && (!windows || windows_rules())
}

#[cfg(test)]
#[path = "anchored_tests.rs"]
mod tests;
