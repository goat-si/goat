//! What a host prepares for the Vault fence before its first session: the folders of GOAT's terminal socket, and the
//! list of everything that decides which host and launcher start next.

use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};

use super::paths::real_path;

/// The folder of the terminal server's socket and logs, below the runtime folder and below the state folder.
const TERMINAL_FOLDER: &str = "herdr-core";

/// Where the terminal server may put its socket. The first exists only with a runtime folder.
pub fn terminal_folders(
    home: &Path,
    runtime_dir: Option<&Path>,
    state_home: Option<&Path>,
) -> Vec<PathBuf> {
    let state = state_home.map_or_else(|| home.join(".local/state"), Path::to_path_buf);
    (runtime_dir.into_iter())
        .map(Path::to_path_buf)
        .chain([state])
        .map(|dir| dir.join(TERMINAL_FOLDER))
        .collect()
}

/// Make the missing [terminal_folders], for this user alone. A folder that appeared during a session could not be
/// hidden from it any more.
pub fn prepare_terminal_folders(
    home: &Path,
    runtime_dir: Option<&Path>,
    state_home: Option<&Path>,
) -> io::Result<Vec<PathBuf>> {
    let folders = terminal_folders(home, runtime_dir, state_home);
    for folder in &folders {
        if let Some(parent) = folder.parent() {
            std::fs::create_dir_all(parent)?;
        }
        match std::fs::DirBuilder::new().mode(0o700).create(folder) {
            Err(err) if err.kind() != io::ErrorKind::AlreadyExists => return Err(err),
            _ => check_private_folder(folder)?,
        }
    }
    Ok(folders)
}

/// A real folder of this user, not a link to one.
pub(crate) fn check_private_folder(folder: &Path) -> io::Result<()> {
    let meta = folder.symlink_metadata()?;
    // SAFETY: infallible query.
    if meta.is_dir() && meta.uid() == unsafe { libc::geteuid() } {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        format!("{folder:?} is not a folder of this user"),
    ))
}

/// What a host knows about its own installation.
#[derive(Debug, Clone, Copy)]
pub struct InstallInputs<'a> {
    /// The running host's program.
    pub host_program: &'a Path,
    pub launcher: &'a Path,
    /// Links that start a host, such as `~/.local/bin/goat2-host`. One that does not lead into the installation is
    /// left out, because an agent could aim it at a folder that has to stay writable.
    pub links: &'a [PathBuf],
    /// Service definitions and the AppImage file. Missing ones are left out.
    pub files: &'a [PathBuf],
}

/// The paths for [super::FenceInputs::install_paths]. The whole installation is among them, so a version that an update
/// adds later is protected too.
pub fn install_paths(inputs: &InstallInputs<'_>, home: Option<&Path>) -> io::Result<Vec<PathBuf>> {
    let home = home.map(real_path).transpose()?;
    let mut roots: Vec<PathBuf> = Vec::new();
    for program in [inputs.host_program, inputs.launcher] {
        let root = install_root(&real_path(program)?);
        if root.parent().is_none() || home.as_ref().is_some_and(|home| home.starts_with(&root)) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{program:?} lies directly in a folder that has to stay writable"),
            ));
        }
        if !roots.contains(&root) {
            roots.push(root);
        }
    }
    let mut more = Vec::new();
    for link in inputs.links {
        if if_there(link, real_path(link))?
            .is_some_and(|real| roots.iter().any(|root| real.starts_with(root)))
        {
            more.push(link.clone());
        }
    }
    for file in inputs.files {
        if if_there(file, file.metadata())?.is_some_and(|meta| meta.is_file()) {
            more.push(file.clone());
        }
    }
    roots.extend(more);
    Ok(roots)
}

/// What a look at `path` found. None when nothing is there, or a link that leads nowhere. Every other error counts, because an
/// agent can keep GOAT from looking with the permissions of a folder, and what is left out then is open to it.
pub fn if_there<T>(path: &Path, found: io::Result<T>) -> io::Result<Option<T>> {
    match found {
        Ok(found) => Ok(Some(found)),
        Err(err)
            if matches!(
                err.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) || err.raw_os_error() == Some(libc::ELOOP) =>
        {
            Ok(None)
        }
        Err(err) => Err(io::Error::new(
            err.kind(),
            format!("{}: {err}", path.display()),
        )),
    }
}

/// The folder that holds all versions, the outermost app bundle, or the program's own folder.
fn install_root(program: &Path) -> PathBuf {
    let folders = || program.ancestors().skip(1);
    let versioned = folders().find_map(|dir| {
        let is_version = ["versions", "current", "previous"]
            .iter()
            .any(|name| dir.file_name().is_some_and(|dir| dir == *name));
        let prefix = dir.parent()?;
        (is_version && prefix.join("versions").is_dir()).then(|| prefix.to_path_buf())
    });
    versioned
        .or_else(|| {
            (folders()
                .filter(|dir| dir.extension().is_some_and(|ext| ext == "app"))
                .last())
            .map(Path::to_path_buf)
        })
        .or_else(|| program.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("/"))
}

#[cfg(test)]
#[path = "vault_fence_install_tests.rs"]
mod tests;
