//! Folders for temporary files of GOAT itself and of what it starts without the fence.
//!
//! Agents run as the same user, so they can open whatever lies in the system's temporary folder: the sockets of GOAT's
//! helpers, scripts that run a moment later, settings that a program reads. While a fence is installed, such a folder lies
//! in GOAT's data folder, where agents see nothing of it. One that was made before is hidden by its name from every agent
//! that starts later, see [open_host_folders].

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use super::{PrivateFolder, installed};

/// How the names of these folders begin. A program behind the fence cannot use one, so what such a program has to read or write
/// must have another name. A host that crashed leaves some behind, see [hide_left_folders].
const PREFIXES: &[&str] = &[
    "g2p-",
    "g2-tui-",
    "goat2-cdp-",
    "goat2-claude-login-",
    "goat2-claude-text-",
    "goat2-codex-text-",
    "goat2-cua-",
    "goat2-dlin-",
    "goat2-install-",
    "goat2-sim-shot-",
    "goat2-up-",
];
/// The most folders of earlier hosts that this process looks at. Agents can make any number with such names.
const MAX_LEFT: usize = 4096;
/// The most of them in one policy, which has a limit of its own. On macOS the fence hides the others by the beginning of their
/// names.
const MAX_LEFT_IN_POLICY: usize = 64;

/// The folders of GOAT that lie where agents could open them.
static OPEN: Mutex<BTreeMap<PathBuf, Whose>> = Mutex::new(BTreeMap::new());

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Whose {
    /// Something of this process makes it, now or later.
    Own,
    /// Its name is always the same, and what uses it makes it.
    Known,
    /// Found under one of [PREFIXES]. Agents can make any number of these.
    Left,
}

static TOO_MANY: AtomicBool = AtomicBool::new(false);

fn open() -> MutexGuard<'static, BTreeMap<PathBuf, Whose>> {
    OPEN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The folders outside the data folder that are still in use. A fence hides them from every agent that it starts.
pub fn open_host_folders() -> Vec<PathBuf> {
    open().keys().cloned().collect()
}

/// [open_host_folders] for a policy.
pub fn host_folders_for_policy() -> Vec<PathBuf> {
    let open = open();
    let (left, ours): (Vec<_>, Vec<_>) = open.iter().partition(|(_, whose)| **whose == Whose::Left);
    let all = ours
        .into_iter()
        .chain(left.into_iter().take(MAX_LEFT_IN_POLICY));
    all.map(|(path, _)| path.clone()).collect()
}

/// False when there were more folders of earlier hosts than anybody looked at, or when they could not be listed. GOAT then cannot say what it must not open.
pub fn knows_all_host_folders() -> bool {
    !TOO_MANY.load(Ordering::SeqCst)
}

/// Those that something of this process makes, now or later. The fence on Linux can hide only what is there, so a host makes
/// them before it starts an agent.
pub fn own_host_folders() -> Vec<PathBuf> {
    let open = open();
    let own = open.iter().filter(|(_, whose)| **whose == Whose::Own);
    own.map(|(path, _)| path.clone()).collect()
}

/// Hide what earlier hosts, or other ones that run now, have in the temporary folders. They may still use it, so nothing is
/// removed. Call it before an agent starts, because agents can make any number of such names.
/// The answer is [knows_all_host_folders].
pub fn hide_left_folders() -> bool {
    let knows_all = hide_left_in(&parents(), MAX_LEFT);
    TOO_MANY.store(!knows_all, Ordering::SeqCst);
    knows_all
}

/// Where such folders lie, on every host of this user.
fn parents() -> BTreeSet<PathBuf> {
    // Without the slash that the variable ends with on macOS, so that one folder does not count twice.
    let temporary = std::env::temp_dir().components().collect();
    BTreeSet::from([temporary, PathBuf::from("/tmp")])
}

/// How the paths of these folders begin. The fence on macOS hides whatever begins so. On Linux only [open_host_folders] counts.
pub fn host_folder_names() -> Vec<PathBuf> {
    let parents = parents();
    let names = parents
        .iter()
        .flat_map(|parent| PREFIXES.iter().map(|name| parent.join(name)));
    names.collect()
}

/// False when there are more than `most`, or when a folder could not be listed. An agent can take that permission away.
fn hide_left_in(parents: &BTreeSet<PathBuf>, most: usize) -> bool {
    let mut found = 0;
    let mut look_in = |parent: &Path| -> io::Result<bool> {
        for entry in std::fs::read_dir(parent)? {
            let entry = entry?;
            let name = entry.file_name();
            let is_ours = |name: &str| PREFIXES.iter().any(|prefix| name.starts_with(prefix));
            if !name.to_str().is_some_and(is_ours) {
                continue;
            }
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => {}
                Ok(_) => continue,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            }
            if found == most {
                return Ok(false);
            }
            found += 1;
            open().entry(entry.path()).or_insert(Whose::Left);
        }
        Ok(true)
    };
    let mut knows_all = true;
    for parent in parents {
        knows_all &= match look_in(parent) {
            Ok(all) => all,
            Err(error) => error.kind() == io::ErrorKind::NotFound,
        };
    }
    knows_all
}

/// For a socket or folder of the host with a name that others know, outside its data folder. Agents that start from now on do not
/// see it. Refused while a fence is installed, because agents that run already would.
pub fn hide_from_agents(path: &Path) -> io::Result<()> {
    open().insert(path.to_path_buf(), Whose::Known);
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
        // What could not be removed stays hidden.
        if self.0.symlink_metadata().is_err() {
            open().remove(&self.0);
        }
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
        open().insert(path.clone(), Whose::Own);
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
        open().insert(path.clone(), Whose::Own);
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
    debug_assert!(PREFIXES.contains(&prefix), "{prefix} belongs in PREFIXES");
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
