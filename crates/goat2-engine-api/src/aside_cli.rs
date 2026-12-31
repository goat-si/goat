//! Finding and starting the official Aside CLI, the same way for the status check and the bridge.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

use crate::{cli, windows_installs};

/// Reads a variable of the environment the CLI runs in.
pub type Variables<'a> = &'a dyn Fn(&str) -> Option<OsString>;

fn set(variables: Variables<'_>, name: &str) -> Option<OsString> {
    variables(name).filter(|value| !value.is_empty())
}

fn text(variables: Variables<'_>, name: &str) -> Option<String> {
    let value = set(variables, name)?.into_string().ok()?;
    Some(value.trim().to_owned()).filter(|value| !value.is_empty())
}

/// The Aside CLI: `ASIDE_BIN`, outside Windows `~/.local/bin/aside`, then PATH, and on Windows the
/// folder of the official installer. A host that started before the install has the old PATH.
/// Only `variables` decide, so the check and the bridge agree.
pub fn find(variables: Variables<'_>) -> Option<PathBuf> {
    if let Some(chosen) = text(variables, "ASIDE_BIN") {
        return Some(chosen.into());
    }
    if cfg!(windows) {
        return find_on_windows(variables);
    }
    if let Some(home) = set(variables, "HOME").or_else(|| set(variables, "USERPROFILE")) {
        let local = Path::new(&home).join(".local").join("bin").join("aside");
        if local.is_file() {
            return Some(local);
        }
    }
    let path = set(variables, "PATH");
    cli::candidates(Path::new("aside"), path.as_deref()).find(|found| found.is_absolute())
}

/// A native program anywhere on PATH, then an npm shim there, then the official install.
fn find_on_windows(variables: Variables<'_>) -> Option<PathBuf> {
    let is_file = |file: &Path| file.is_file();
    let path = text(variables, "PATH");
    let native = windows_installs::std_native("aside", path.as_deref(), &[], &is_file);
    native
        .filter(|found| found.is_absolute())
        .or_else(|| {
            crate::path_env::split_windows(path.as_deref()?)
                .iter()
                .map(|folder| Path::new(folder.trim()).join("aside.cmd"))
                .find(|shim| {
                    shim.is_absolute() && shim.is_file() && launch(shim, variables).is_ok()
                })
        })
        .or_else(|| {
            let read = |name: &str| text(variables, name);
            windows_installs::installed_cli("aside", &read, &is_file)
        })
}

/// The program to start for the CLI at `cli`, and the arguments before the caller's own. On Windows an
/// npm shim runs what it names, and no script goes through `cmd.exe`, which would read a prompt as
/// commands.
pub fn launch(cli: &Path, variables: Variables<'_>) -> io::Result<(PathBuf, Vec<OsString>)> {
    // A bare name would let a relative PATH entry choose the program.
    if cli.as_os_str().is_empty() {
        let missing = "it is not installed. Install it in Aside under Settings > Developers";
        return Err(io::Error::new(io::ErrorKind::NotFound, missing));
    }
    if cfg!(windows) {
        let path = set(variables, "PATH");
        let pathext = set(variables, "PATHEXT");
        if let Some(found) =
            crate::windows_shim::resolve_on_host(cli, path.as_deref(), pathext.as_deref())
        {
            return Ok(found.into_parts());
        }
        let extension = cli.extension().and_then(|extension| extension.to_str());
        let is = |kind: &&str| extension.is_some_and(|found| found.eq_ignore_ascii_case(kind));
        if ["cmd", "bat", "ps1"].iter().any(is) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "it is a script that GOAT does not run",
            ));
        }
    }
    Ok((cli.to_path_buf(), Vec::new()))
}

/// Whether the Aside app is installed at one of its usual places.
pub fn app_installed(variables: Variables<'_>) -> bool {
    if cfg!(windows) {
        let app = Path::new("Aside").join("Application").join("Aside.exe");
        ["LOCALAPPDATA", "ProgramFiles"].iter().any(|root| {
            set(variables, root).is_some_and(|root| Path::new(&root).join(&app).is_file())
        })
    } else {
        cfg!(target_os = "macos") && Path::new("/Applications/Aside.app").is_dir()
    }
}
