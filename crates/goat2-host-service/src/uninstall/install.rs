//! The launchers, versions and other files of one install prefix.
use std::path::{Path, PathBuf};

use super::{Entry, Kind, Report, Request};
use crate::desktop_link::{self, DesktopLink};

/// Every launcher an install may have.
const LAUNCHERS: [&str; 4] = ["goat2-host", "goat2", "goat2-pen", "goat2-pen-rust"];
/// Staging folders in `versions/`: the installers', `update`'s and its kept releases.
const STAGING: [&str; 4] = [
    ".install.",
    ".i-",
    ".update.",
    crate::update::activation::KEPT_PREFIX,
];
/// An installer does not take the update lock, so a staging folder this young may be in use.
const STAGING_IN_USE: std::time::Duration = std::time::Duration::from_secs(3600);

#[derive(Debug, PartialEq, Eq)]
enum Launcher {
    Absent,
    Owned,
    Foreign(String),
}

fn real(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Whose launcher `path` is. Unix launchers are links into `<prefix>/versions`; Windows ones are the installer's shims.
fn launcher(request: &Request, path: &Path) -> Launcher {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Launcher::Absent,
        Err(e) => return Launcher::Foreign(format!("it cannot be read ({e})")),
    };
    if cfg!(windows) {
        let shim = meta.is_file()
            && std::fs::read_to_string(path).is_ok_and(|text| {
                text.lines().next() == Some(crate::update::relocation::SHIM_MARKER)
            });
        return if shim {
            Launcher::Owned
        } else {
            Launcher::Foreign("the GOAT installer did not write it".into())
        };
    }
    if !meta.file_type().is_symlink() {
        return Launcher::Foreign("it is a file of its own, not a link the installer made".into());
    }
    let versions = request.prefix.join("versions");
    let target = std::fs::read_link(path).unwrap_or_default();
    let owned = match std::fs::canonicalize(path) {
        Ok(target) => target.starts_with(real(&versions)),
        // A link whose version is gone still names it. Only a plain absolute path is read that way.
        Err(_) => {
            let plain = target.is_absolute()
                && !target
                    .components()
                    .any(|c| matches!(c, std::path::Component::ParentDir));
            plain && (target.starts_with(&versions) || target.starts_with(real(&versions)))
        }
    };
    if owned {
        Launcher::Owned
    } else {
        Launcher::Foreign(format!("it leads to {}", target.display()))
    }
}

fn launcher_paths(request: &Request) -> Vec<PathBuf> {
    LAUNCHERS
        .iter()
        .map(|name| crate::update::activation::launcher_file(&request.bin, name))
        .collect()
}

pub(super) fn owned_launchers(request: &Request) -> Vec<PathBuf> {
    launcher_paths(request)
        .into_iter()
        .filter(|path| launcher(request, path) == Launcher::Owned)
        .collect()
}

/// The `goat2` link of the Linux desktop app, which has no uninstaller of its own. It is no part of the server install,
/// so it goes also while another data folder uses that one. Ok says why it goes, Err why it stays.
fn desktop_link(request: &Request) -> Option<(PathBuf, Result<String, String>)> {
    let path = request.bin.join("goat2");
    let found = match desktop_link::read(&path)? {
        DesktopLink::Gone(app) => Ok(format!(
            "the goat2 command of a desktop app that is gone ({})",
            app.display()
        )),
        DesktopLink::Live(app) if request.app.as_ref() == Some(&app) => Ok(format!(
            "the goat2 command of the desktop app in {}. The app itself stays, and starting it makes the command again. \
             Delete that folder to remove the app",
            app.display()
        )),
        DesktopLink::Live(app) => Err(format!(
            "it belongs to the desktop app in {}",
            app.display()
        )),
    };
    Some((path, found))
}

/// What an entry of the prefix or its `versions/` is; Err says why it stays.
fn version_entry(path: &Path, name: &str) -> Result<(Kind, String), String> {
    let meta = std::fs::symlink_metadata(path).map_err(|e| format!("it cannot be read ({e})"))?;
    let host = if cfg!(windows) {
        "goat2-host.exe"
    } else {
        "goat2-host"
    };
    if [
        crate::update::activation::JOURNAL,
        crate::update::FEED_SERIAL_FILE,
        crate::update::FEED_SERIAL_LOCK,
    ]
    .contains(&name)
        && meta.is_file()
    {
        return Ok((Kind::InstallFile, "update record".into()));
    }
    if meta.is_dir() && STAGING.iter().any(|prefix| name.starts_with(prefix)) {
        let young = meta
            .modified()
            .ok()
            .and_then(|at| at.elapsed().ok())
            .is_none_or(|age| age < STAGING_IN_USE);
        let updaters = name.starts_with(".update.")
            || name.starts_with(crate::update::activation::KEPT_PREFIX);
        // The update lock is held, so update's own folders are nobody's.
        return if young && !updaters {
            Err("an install that started within the last hour may still use it".into())
        } else {
            Ok((Kind::InstallFile, "leftover of an install or update".into()))
        };
    }
    if meta.is_dir()
        && crate::update::valid_version(name)
        && std::fs::symlink_metadata(path.join(host)).is_ok_and(|m| m.is_file())
    {
        return Ok((Kind::Version, "installed version".into()));
    }
    Err("GOAT did not create it".into())
}

fn prefix_entry(request: &Request, path: &Path, name: &str) -> Result<Option<String>, String> {
    use crate::{keepalive, update};
    let meta = std::fs::symlink_metadata(path).map_err(|e| format!("it cannot be read ({e})"))?;
    let folders = ["versions", "current", "previous"];
    if meta.is_dir() && (folders.contains(&name) || (cfg!(windows) && name == "bin")) {
        return Ok(None);
    }
    let known_file = (keepalive::FILES.contains(&name) && name != keepalive::SCRIPT)
        || name == "update.lock"
        || name.starts_with(".keepalive.");
    if meta.is_file() && known_file {
        return Ok(Some("install record or log".into()));
    }
    let default = update::default_prefix().is_ok_and(|p| real(&p) == real(&request.prefix));
    let known_folder = name == update::DELTA_BASE_DIR
        || name == update::relocation::RELOCATED_DIR
        || name.starts_with(".current.new.")
        || (name == "activation" && default);
    if meta.is_dir() && known_folder {
        return Ok(Some("update files".into()));
    }
    // The keepalive's own step removes or reports its script.
    if name == keepalive::SCRIPT {
        return Ok(None);
    }
    Err("GOAT did not create it".into())
}

/// Whether `name` in `current/` or `previous/` is a service's copy of a version (or a swap record beside it).
fn is_service_copy(name: &str) -> bool {
    let name = name.trim_start_matches('.');
    name.starts_with("goat2-host") || name.starts_with("si.goat.goat2.host")
}

fn children(dir: &Path) -> Vec<(PathBuf, String)> {
    let mut found: Vec<(PathBuf, String)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| (e.path(), e.file_name().to_string_lossy().into_owned()))
        .collect();
    found.sort();
    found
}

/// The install's own entries in the order they go (launchers before the versions they lead to), and what is not GOAT's.
fn entries(request: &Request) -> (Vec<Entry>, Vec<Entry>) {
    let (mut own, mut foreign) = (Vec::new(), Vec::new());
    let desktop = desktop_link(request).map(|(path, _)| path);
    for path in launcher_paths(request) {
        if desktop.as_ref() == Some(&path) {
            continue;
        }
        match launcher(request, &path) {
            Launcher::Absent => {}
            Launcher::Owned => own.push(Entry::new(Kind::Launcher, path, "launcher")),
            Launcher::Foreign(why) => foreign.push(Entry::new(Kind::Launcher, path, why)),
        }
    }
    let mut add = |path: PathBuf, found: Result<(Kind, String), String>| match found {
        Ok((kind, detail)) => own.push(Entry::new(kind, path, detail)),
        Err(why) => foreign.push(Entry::new(Kind::InstallFile, path, why)),
    };
    for (path, name) in children(&request.prefix.join("versions")) {
        let found = version_entry(&path, &name);
        add(path, found);
    }
    for folder in ["current", "previous"] {
        for (path, name) in children(&request.prefix.join(folder)) {
            let found = if is_service_copy(&name) {
                Ok((Kind::InstallFile, "the service's copy of a version".into()))
            } else {
                Err("GOAT did not create it".into())
            };
            add(path, found);
        }
    }
    for (path, name) in children(&request.prefix) {
        match prefix_entry(request, &path, &name) {
            Ok(None) => {}
            Ok(Some(detail)) => add(path, Ok((Kind::InstallFile, detail))),
            Err(why) => add(path, Err(why)),
        }
    }
    (own, foreign)
}

fn in_use(own: Vec<Entry>, used_by: &[String]) -> impl Iterator<Item = Entry> {
    let why = format!("still used by {}", used_by.join(", "));
    own.into_iter().map(move |e| Entry {
        detail: why.clone(),
        ..e
    })
}

pub(super) fn plan(request: &Request, used_by: &[String], plan: &mut super::Plan) {
    let (own, foreign) = entries(request);
    plan.skipped.extend(foreign);
    if used_by.is_empty() {
        plan.remove.extend(own);
    } else {
        plan.skipped.extend(in_use(own, used_by));
    }
    match desktop_link(request) {
        Some((path, Ok(why))) => plan.remove.push(Entry::new(Kind::Launcher, path, why)),
        Some((path, Err(why))) => plan.skipped.push(Entry::new(Kind::Launcher, path, why)),
        None => {}
    }
    path_note(request, &mut plan.kept);
}

/// The Windows installer adds the launcher folder to the user's PATH; the person removes that entry.
fn path_note(request: &Request, kept: &mut Vec<Entry>) {
    if cfg!(windows) && request.bin.is_dir() {
        kept.push(Entry::new(
            Kind::InstallFile,
            request.bin.clone(),
            "its entry in your user PATH stays; remove it in the Windows environment variables",
        ));
    }
}

/// Removes one entry: a link as a link (a Windows junction too), a folder with what is in it.
fn remove(path: &Path) -> std::io::Result<()> {
    let meta = std::fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        return std::fs::remove_file(path).or_else(|e| {
            if cfg!(windows) {
                std::fs::remove_dir(path)
            } else {
                Err(e)
            }
        });
    }
    if meta.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    }
}

pub(super) fn apply(request: &Request, used_by: &[String], report: &mut Report) {
    match desktop_link(request) {
        Some((path, Ok(why))) => match std::fs::remove_file(&path) {
            Ok(()) => report.removed.push(Entry::new(Kind::Launcher, path, why)),
            Err(e) => report.failed.push(Entry::new(
                Kind::Launcher,
                path,
                format!("it was not removed: {e}"),
            )),
        },
        Some((path, Err(why))) => report.skipped.push(Entry::new(Kind::Launcher, path, why)),
        None => {}
    }
    // Looked up again now, so only what is GOAT's at this moment goes.
    let (own, foreign) = entries(request);
    report.skipped.extend(foreign);
    if !used_by.is_empty() {
        report.skipped.extend(in_use(own, used_by));
        return;
    }
    let running = std::env::current_exe().map(|exe| real(&exe)).ok();
    for entry in own {
        let Some(path) = entry.path.clone() else {
            continue;
        };
        if entry.kind == Kind::Launcher && launcher(request, &path) != Launcher::Owned {
            continue;
        }
        // Windows keeps a running program's file: this command's own version stays until it ends.
        if cfg!(windows)
            && running
                .as_ref()
                .is_some_and(|exe| exe.starts_with(real(&path)))
        {
            report.kept.push(Entry {
                detail: "this command runs from it; delete the folder after the command ends"
                    .into(),
                ..entry
            });
            continue;
        }
        match remove(&path) {
            Ok(()) => report.removed.push(entry),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => report.failed.push(Entry {
                detail: format!("it was not removed: {e}"),
                ..entry
            }),
        }
    }
    // Only empty folders go: anything left in them was reported above.
    for folder in ["versions", "current", "previous", "bin"] {
        if folder != "bin" || cfg!(windows) {
            let _ = std::fs::remove_dir(request.prefix.join(folder));
        }
    }
    if std::fs::remove_dir(&request.prefix).is_ok() {
        report.removed.push(Entry::new(
            Kind::InstallFile,
            request.prefix.clone(),
            "install folder",
        ));
    }
    path_note(request, &mut report.kept);
}
