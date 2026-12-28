//! Codex's SQLite databases in an instance home on Windows.
//!
//! SQLite keeps the log of a database beside the name it was opened by. On Unix it follows a symlink
//! to the real file first, on Windows it does not, so a database open under two names gets two logs
//! and loses writes. An instance home there holds no link to a shared database: Codex opens the shared
//! ones in the shared home, or goes on with those the account already has of its own
//! ([super::HomeLayout::database_home]).

use std::io;
use std::path::Path;

use goat2_engine_api::private_fs;

use super::overlay_manifest::{OverlayManifest, manifest_key};
#[cfg(windows)]
use super::overlay_ops::WindowsOps;
use super::overlay_ops::{LinkState, OverlayOps, fs_error, is_in_use_error};
use super::{HomeLayoutError, absolute};

/// A SQLite database, or one of the files SQLite keeps beside it.
pub(super) fn is_database_file(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    [".sqlite", ".sqlite-wal", ".sqlite-shm", ".sqlite-journal"]
        .iter()
        .any(|suffix| name.ends_with(suffix))
}

fn is_main_file(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".sqlite")
}

/// Removes the links to the shared databases that older setups made. A database the instance made
/// itself stays, and so does a copy: the log beside it may hold what only this account wrote.
///
/// A Codex that an older setup started for this account may still run (one in a terminal outlives the
/// host) and use a link with a log of its own. Nothing else may open that database until it ends, so
/// the setup stops with [HomeLayoutError::DatabaseInUse]. Windows tells the two accounts apart: it
/// removes a hard link while its file is open by another name, the first account's, and refuses only
/// while it is open by this one.
pub(super) fn release_links(
    shared: &Path,
    effective: &Path,
    manifest: &mut OverlayManifest,
    ops: &dyn OverlayOps,
) -> Result<(), HomeLayoutError> {
    // Then both accounts open them there, by one name.
    if is_configured_folder(shared, effective, ops) {
        return Ok(());
    }
    for entry in std::fs::read_dir(effective).map_err(fs_error("readDirectory", effective, None))? {
        let entry = entry.map_err(fs_error("readDirectory", effective, None))?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if !is_database_file(&name) {
            continue;
        }
        let link = effective.join(&name);
        let state = ops.link_state(&link)?;
        if is_shared(&state, &link, &shared.join(&name), ops)? {
            let in_use = || HomeLayoutError::DatabaseInUse {
                entry: name.clone(),
                path: link.clone(),
            };
            // Asked first: a symbolic link goes even while its database is open.
            let log = format!("{name}-wal");
            if is_main_file(&name) && is_own_file_in_use(&effective.join(&log), &shared.join(&log))?
            {
                return Err(in_use());
            }
            let removed = match &state {
                LinkState::PlainFile => std::fs::remove_file(&link),
                _ => ops.remove_link(&link, &state),
            };
            match removed {
                Ok(()) => {}
                Err(err) if is_in_use_error(&err) => return Err(in_use()),
                Err(err) => return Err(fs_error("remove", &link, None)(err)),
            }
        }
        manifest
            .entries
            .remove(&manifest_key(&name, ops.case_insensitive()));
    }
    Ok(())
}

/// Whether the shared config.toml, which wins over the environment, names the instance home.
fn is_configured_folder(shared: &Path, effective: &Path, ops: &dyn OverlayOps) -> bool {
    std::fs::read_to_string(shared.join("config.toml"))
        .ok()
        .and_then(|text| crate::state_volume::parse_sqlite_home_from_toml(&text))
        .is_some_and(|folder| ops.paths_match(Path::new(&folder), effective))
}

/// Whether `link`, in the instance home, is the shared file at `target` by another name.
fn is_shared(
    state: &LinkState,
    link: &Path,
    target: &Path,
    ops: &dyn OverlayOps,
) -> Result<bool, HomeLayoutError> {
    match state {
        LinkState::Symlink {
            target: existing, ..
        } => {
            let folder = link.parent().unwrap_or(link);
            Ok(ops.paths_match(&absolute(&folder.join(existing)), target))
        }
        LinkState::PlainFile => private_fs::same_file_identity(link, target).map_err(fs_error(
            "readLink",
            link,
            Some(target),
        )),
        _ => Ok(false),
    }
}

/// Whether another program has `own` open, a file that is not the one at `shared`.
fn is_own_file_in_use(own: &Path, shared: &Path) -> Result<bool, HomeLayoutError> {
    match std::fs::symlink_metadata(own) {
        Ok(meta) if private_fs::is_link_or_reparse_point(&meta) => return Ok(false),
        Ok(_) => {}
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(fs_error("readLink", own, None)(err)),
    }
    if private_fs::same_file_identity(own, shared).map_err(fs_error(
        "readLink",
        own,
        Some(shared),
    ))? {
        return Ok(false);
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    // Refused while anyone else has it open.
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, 0);
    match options.open(own) {
        Ok(_) => Ok(false),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(err) if is_in_use_error(&err) => Ok(true),
        Err(err) => Err(fs_error("readFile", own, None)(err)),
    }
}

/// Which databases an instance home holds. An empty file is none yet.
#[cfg(windows)]
#[derive(Default)]
struct MainFiles {
    own: bool,
    linked: bool,
}

#[cfg(windows)]
fn main_files(
    shared: &Path,
    effective: &Path,
    ops: &dyn OverlayOps,
) -> Result<MainFiles, HomeLayoutError> {
    let mut found = MainFiles::default();
    for entry in std::fs::read_dir(effective).map_err(fs_error("readDirectory", effective, None))? {
        let name = entry
            .map_err(fs_error("readDirectory", effective, None))?
            .file_name();
        let path = effective.join(&name);
        if !is_main_file(&name.to_string_lossy())
            || !std::fs::metadata(&path).is_ok_and(|meta| meta.is_file() && meta.len() > 0)
        {
            continue;
        }
        match is_shared(&ops.link_state(&path)?, &path, &shared.join(&name), ops)? {
            true => found.linked = true,
            false => found.own = true,
        }
    }
    Ok(found)
}

/// Whether the account goes on with databases of its own: it has some, and no shared one is linked.
#[cfg(windows)]
pub(super) fn keeps_own(shared: &Path, effective: &Path) -> bool {
    main_files(shared, effective, &WindowsOps).is_ok_and(|found| found.own && !found.linked)
}
