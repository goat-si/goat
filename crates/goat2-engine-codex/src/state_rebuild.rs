//! One repair of a damaged Codex database that keeps the damaged files.
//!
//! Codex repairs its own local databases at startup: it moves a damaged one to `db-backups/` and
//! rebuilds it from the saved conversations. When that move fails it exits before it answers
//! `initialize`, and every thread of the instance is stuck (seen with 0.180.0 and 0.181.0-alpha.18,
//! docs/design/devlog/2026-12-24-codex-claude-grok-launch-hardening.md). GOAT then moves the files
//! to `goat-db-backups/` beside them and starts Codex once more.
//!
//! Several Codex processes share one home, so nothing is moved unless the database is one of this
//! launch's own, no process has it open, and nothing wrote to it since the failed start. Nothing is
//! deleted or overwritten. Each database is repaired at most once while this host runs.

use std::collections::HashMap;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use goat2_engine_api::SessionSpec;

use crate::engine::{CodexEngineOptions, instance_layout, instance_options};
use crate::home_layout::HomeLayout;
use crate::process::Launch;

/// The folder, beside the database, that keeps what a repair moved.
const BACKUP_FOLDER: &str = "goat-db-backups";
/// Added to the diagnostics and the error of a start that followed a repair.
pub(crate) const REPAIRED: &str =
    "GOAT moved Codex's damaged local database to goat-db-backups and started Codex again.";

/// Databases repaired by this process, and when.
static DONE: Mutex<Option<HashMap<PathBuf, SystemTime>>> = Mutex::new(None);

/// Repairs the database a failed start named. True when Codex should be started once more: the
/// files were moved, or another session moved them after this start began.
pub(crate) async fn after_failed_start(
    options: &CodexEngineOptions,
    spec: &SessionSpec,
    launch: &Launch,
    stderr: &str,
    spawned: SystemTime,
) -> bool {
    let Some(named) = damaged_database(stderr) else {
        return false;
    };
    let layout = instance_layout(options, spec.instance.as_ref());
    // Without symlinks an overlay home can hold hard links to the shared home's files. Moving one
    // name would split the two homes.
    if cfg!(windows) && matches!(layout, Some(HomeLayout::AuthOverlay { .. })) {
        return false;
    }
    let options = instance_options(options, spec.launch());
    let mut folders = crate::state_volume::resolve_codex_state_paths(&options, layout.as_ref());
    folders.extend(
        (launch.env_set.iter())
            .filter(|(key, _)| key == "CODEX_HOME" || key == "CODEX_SQLITE_HOME")
            .map(|(_, value)| PathBuf::from(value)),
    );
    tokio::task::spawn_blocking(move || repair(&named, &folders, spawned).unwrap_or(false))
        .await
        .unwrap_or(false)
}

/// The database Codex says is damaged: its own verdict line, or an open that failed with SQLite's
/// "not a database" (26) or "malformed" (11).
fn damaged_database(stderr: &str) -> Option<PathBuf> {
    const EXTENSION: &str = ".sqlite";
    let path_after = |line: &str, before: &str, after: &str| {
        let start = line.find(before)? + before.len();
        let rest = &line[start..];
        let end = rest.find(&format!("{EXTENSION}{after}"))? + EXTENSION.len();
        Some(PathBuf::from(&rest[..end]))
    };
    stderr.lines().find_map(|line| {
        path_after(line, "Codex local database at ", " appears damaged").or_else(|| {
            (line.contains("(code: 26)") || line.contains("(code: 11)"))
                .then(|| path_after(line, " DB at ", ":"))
                .flatten()
        })
    })
}

/// Moves the files of `named` away when every condition of the module docs holds.
fn repair(named: &Path, folders: &[PathBuf], spawned: SystemTime) -> io::Result<bool> {
    let folders: Vec<PathBuf> = (folders.iter())
        .filter_map(|folder| folder.canonicalize().ok())
        .collect();
    let ours = |path: &Path| {
        let parent = path.parent().and_then(|parent| parent.canonicalize().ok());
        parent.is_some_and(|parent| folders.contains(&parent))
    };
    if !named.is_absolute() || !ours(named) {
        return Ok(false);
    }
    let mut done = DONE.lock().map_err(|_| io::ErrorKind::Other)?;
    let done = done.get_or_insert_with(HashMap::new);
    // An overlay home links to the shared home's file: that file is repaired and the link stays.
    // The name stands in for the file once it is gone.
    let database = match named.canonicalize() {
        Ok(file) => file,
        Err(_) => link_target(named),
    };
    if let Some(at) = done.get(&database) {
        return Ok(*at > spawned);
    }
    let is_database = database.extension().is_some_and(|ext| ext == "sqlite");
    if !is_database || !ours(&database) || !plain_file(&database)? {
        return Ok(false);
    }
    let sidecars = ["-wal", "-shm"].map(|suffix| with_suffix(&database, suffix));
    if !unchanged_since(&database, spawned)? || !unchanged_since(&sidecars[0], spawned)? {
        return Ok(false);
    }
    // Last, because closing these files drops any lock this process has on them.
    let Some(_held) = lock::unused(&database, &sidecars[1]) else {
        return Ok(false);
    };
    move_away(&database, &sidecars)?;
    done.insert(database, SystemTime::now());
    Ok(true)
}

fn link_target(named: &Path) -> PathBuf {
    let parent = named.parent().unwrap_or(named);
    let target = std::fs::read_link(named).map_or_else(|_| named.into(), |to| parent.join(to));
    let folder = target
        .parent()
        .and_then(|parent| parent.canonicalize().ok());
    match (folder, target.file_name()) {
        (Some(folder), Some(name)) => folder.join(name),
        _ => target,
    }
}

fn with_suffix(database: &Path, suffix: &str) -> PathBuf {
    let mut name = OsString::from(database);
    name.push(suffix);
    name.into()
}

/// A regular file under one name: a hard link would keep a second name on what is moved.
fn plain_file(path: &Path) -> io::Result<bool> {
    let meta = std::fs::symlink_metadata(path)?;
    #[cfg(unix)]
    let one_name = std::os::unix::fs::MetadataExt::nlink(&meta) == 1;
    // The standard library gives no link count on Windows; overlay homes are refused earlier.
    #[cfg(not(unix))]
    let one_name = true;
    Ok(meta.is_file() && one_name)
}

/// Whether `path` was last changed before `at` (a missing file was).
fn unchanged_since(path: &Path, at: SystemTime) -> io::Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => Ok(meta.is_file() && meta.modified()? < at),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(true),
        Err(error) => Err(error),
    }
}

/// Moves the log files, then the database: a new database must never meet the old `-wal`. Puts
/// everything back when one move fails.
fn move_away(database: &Path, sidecars: &[PathBuf; 2]) -> io::Result<()> {
    let folder = new_backup_folder(database.parent().unwrap_or(database))?;
    let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
    for from in [&sidecars[0], &sidecars[1], &database.to_path_buf()] {
        let Some(name) = from.file_name() else {
            continue;
        };
        let to = folder.join(name);
        match std::fs::rename(from, &to) {
            Ok(()) => moved.push((from.clone(), to)),
            Err(error) if error.kind() == io::ErrorKind::NotFound && from != database => {}
            Err(error) => {
                for (from, to) in moved.iter().rev() {
                    // A link never replaces a file that took the name meanwhile.
                    if std::fs::hard_link(to, from).is_ok() {
                        let _ = std::fs::remove_file(to);
                    }
                }
                let _ = std::fs::remove_dir(&folder);
                return Err(error);
            }
        }
    }
    // A log written between the moves belongs to the old database too.
    if sidecars[0].exists() {
        let _ = std::fs::rename(&sidecars[0], folder.join("late.sqlite-wal"));
    }
    Ok(())
}

/// A new folder only this user can read, on the database's own volume.
fn new_backup_folder(home: &Path) -> io::Result<PathBuf> {
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    let root = home.join(BACKUP_FOLDER);
    match builder.create(&root) {
        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
        _ if !std::fs::symlink_metadata(&root)?.is_dir() => {
            return Err(io::ErrorKind::NotADirectory.into());
        }
        _ => {}
    }
    let folder = root.join(format!(
        "{}-{}",
        goat2_engine_api::time::now_ms(),
        std::process::id()
    ));
    builder.create(&folder)?;
    Ok(folder)
}

/// SQLite's own file locks: every open connection to a database in WAL mode, also an idle one,
/// holds a shared lock on the database and on its `-shm` file.
#[cfg(unix)]
mod lock {
    use std::fs::File;
    use std::io;
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;
    use std::path::Path;

    /// SQLite's pending, reserved and shared bytes.
    const DATABASE_RANGE: (libc::off_t, libc::off_t) = (0x4000_0000, 512);
    /// The `-shm` lock slots and the byte every connection holds.
    const SHM_RANGE: (libc::off_t, libc::off_t) = (120, 9);

    /// Takes SQLite's locks, held until the result is dropped. `None` when another process has the
    /// database open, or when that cannot be told.
    pub(super) fn unused(database: &Path, shm: &Path) -> Option<Vec<File>> {
        let mut held = vec![take(database, DATABASE_RANGE).ok()?];
        match take(shm, SHM_RANGE) {
            Ok(file) => held.push(file),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(_) => return None,
        }
        Some(held)
    }

    fn take(path: &Path, (start, len): (libc::off_t, libc::off_t)) -> io::Result<File> {
        let file = File::options()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)?;
        // SAFETY: flock is a plain C struct for which all zero bytes are a valid value.
        let mut range: libc::flock = unsafe { std::mem::zeroed() };
        range.l_type = libc::F_WRLCK as _;
        range.l_whence = libc::SEEK_SET as _;
        range.l_start = start;
        range.l_len = len;
        // SAFETY: the descriptor is open for the whole call and range is a valid flock.
        if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETLK, &range) } == -1 {
            return Err(io::Error::last_os_error());
        }
        Ok(file)
    }
}

/// Windows refuses to rename a file SQLite has open, so the move itself is the check.
#[cfg(not(unix))]
mod lock {
    pub(super) fn unused(_: &std::path::Path, _: &std::path::Path) -> Option<()> {
        Some(())
    }
}

#[cfg(all(test, unix))]
#[path = "state_rebuild_tests.rs"]
mod tests;
