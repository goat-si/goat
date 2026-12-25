//! Folders for temporary files of GOAT itself and of what it starts without the fence.
//!
//! Agents run as the same user, so they can open whatever lies in the system's temporary folder: the sockets of GOAT's
//! helpers, scripts that run a moment later, settings that a program reads. While a fence is installed, such a folder lies
//! in GOAT's data folder, where agents see nothing of it. One that was made before is hidden by its name from every agent
//! that starts later, see [open_host_folders].

use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use super::{PrivateFolder, installed};

/// The folders of this process that lie where agents could open them.
static OPEN: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

fn open() -> MutexGuard<'static, BTreeSet<PathBuf>> {
    OPEN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The folders outside the data folder that are still in use. A fence hides them from every agent that it starts.
pub fn open_host_folders() -> Vec<PathBuf> {
    open().iter().cloned().collect()
}

/// For a socket or folder of the host with a name that others know, outside its data folder. Agents that start from now on do not
/// see it. Refused while a fence is installed, because agents that run already would.
pub fn hide_from_agents(path: &Path) -> io::Result<()> {
    open().insert(path.to_path_buf());
    if !installed().is_some_and(|fence| fence.holds_back()) {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::PermissionDenied,
        format!(
            "while the Vault fence is on, GOAT does not use {path:?}, because agents could open it"
        ),
    ))
}

/// A private folder that agents behind the fence do not see. It is removed with this value.
///
/// For files of GOAT and of programs that it starts without the fence. A program behind the fence does not see it either.
#[derive(Debug)]
pub struct HostFolder(Place);

#[derive(Debug)]
enum Place {
    Open(OpenFolder),
    Hidden(PrivateFolder),
}

/// On the list of [open_host_folders] for as long as it lives.
#[derive(Debug)]
struct OpenFolder(PathBuf);

impl Drop for OpenFolder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
        open().remove(&self.0);
    }
}

impl HostFolder {
    /// A new empty folder. Without a fence it lies in the system's temporary folder, and its name begins with `prefix`.
    pub fn new(prefix: &str) -> io::Result<Self> {
        Self::new_in(&std::env::temp_dir(), prefix)
    }

    /// The same, in `parent` without a fence.
    pub fn new_in(parent: &Path, prefix: &str) -> io::Result<Self> {
        if let Some(folder) = hidden()? {
            return Ok(folder);
        }
        let path = named(parent, prefix);
        // On the list first, so that no agent starts in between and sees it.
        open().insert(path.clone());
        if let Err(error) = make(&path) {
            open().remove(&path);
            return Err(error);
        }
        let folder = Self(Place::Open(OpenFolder(path)));
        // A fence that was installed meanwhile may have started an agent before the folder was on the list.
        Ok(hidden()?.unwrap_or(folder))
    }

    /// Only the name of such a folder, for something that starts later and makes the folder itself. While a fence is
    /// installed it is there already.
    pub fn reserve_in(parent: &Path, prefix: &str) -> io::Result<Self> {
        if let Some(folder) = hidden()? {
            return Ok(folder);
        }
        let path = named(parent, prefix);
        open().insert(path.clone());
        let folder = Self(Place::Open(OpenFolder(path)));
        Ok(hidden()?.unwrap_or(folder))
    }

    pub fn path(&self) -> &Path {
        match &self.0 {
            Place::Open(folder) => &folder.0,
            Place::Hidden(folder) => folder.path(),
        }
    }
}

fn hidden() -> io::Result<Option<HostFolder>> {
    let folder = installed().map_or(Ok(None), |fence| fence.private_folder())?;
    Ok(folder.map(|folder| HostFolder(Place::Hidden(folder))))
}

/// Short, because sockets lie in some of them and their paths have a limit.
fn named(parent: &Path, prefix: &str) -> PathBuf {
    let tag = uuid::Uuid::new_v4().simple().to_string();
    parent.join(format!("{prefix}{}", &tag[..16]))
}

/// Fails when something has the name already.
fn make(path: &Path) -> io::Result<()> {
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(path)
}

#[cfg(test)]
#[path = "host_folder_tests.rs"]
mod tests;
