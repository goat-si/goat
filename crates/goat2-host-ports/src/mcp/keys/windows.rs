use super::{DIR, FILE};
use goat2_host_kit::owner_acl::{Kind, Pinned, Verdict};
use std::path::{Path, PathBuf};

/// SQLite's side files next to the database.
const SIDE_FILES: [&str; 3] = ["-wal", "-shm", "-journal"];

/// The data dir, folder and database pins, in that order; held by the store.
pub(super) struct Pins(Vec<Pinned>);

fn side(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

fn exists(path: &Path) -> std::io::Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err),
    }
}

/// The refusal marker in the data folder (decision (b) + refusal marker, coordinator
/// 2026-12-05): written owner-only on the first refusal of an existing store; while it
/// exists the store is refused even if its permissions read as exact again.
const MARKER: &str = "mcp-keys.refused";

/// Why the store is refused, with the one thing the person can do: reset it on purpose
/// (decision (b) after R2). Never "restore permissions and retry": another account may
/// still hold handles it opened while the store was permissive, and an ACL change does not
/// revoke them. `note` says whether the refusal was recorded.
fn refused(why: String, note: &str) -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::PermissionDenied,
        format!(
            "{why}, so GOAT will not open it and keyed MCP calls are refused. To reset it, \
                 quit GOAT, move the mcp-keys folder, any mcp-keys.untrusted-* folder and the \
                 {MARKER} file out of the data folder, and start GOAT again. The saved outcomes \
                 in it are not carried over{note}"
        ),
    )
}

/// Write the owner-only marker (CREATE_NEW with the exact descriptor; a junction or other
/// reparse point at the path is never followed). Returns the note for the reason.
fn record_refusal(data_dir: &Path) -> String {
    match Pinned::create(&data_dir.join(MARKER), Kind::File) {
        Ok(_) => String::new(),
        Err(err) => format!(
            ". This refusal could not be recorded ({:?}), so a later start may not \
                 remember it",
            err.kind()
        ),
    }
}

pub(super) fn private_store(data_dir: &Path) -> std::io::Result<Pins> {
    // The data dir itself must be a real folder: a junction's target is not what is checked.
    let data = Pinned::open_readonly(data_dir, Kind::Dir)?;
    let dir = data_dir.join(DIR);
    // A recorded refusal holds before anything in mcp-keys is opened, whatever the store's
    // permissions read now, and also with no mcp-keys folder (it may have been moved while
    // the marker stayed): only the full reset clears it.
    let marker = data_dir.join(MARKER);
    if exists(&marker)? {
        let missing = if exists(&dir)? {
            ""
        } else {
            " (no mcp-keys folder is present)"
        };
        return Err(refused(
            format!(
                "a refusal of the key store is recorded in {}{missing}",
                marker.display()
            ),
            "",
        ));
    }
    let existed = exists(&dir)?;
    if !existed {
        if let Some(aside) = set_aside_store(data_dir)? {
            return Err(refused(
                format!(
                    "a key store was set aside ({}) and none is in its place",
                    aside.display()
                ),
                "",
            ));
        }
        create(data_dir, &dir)?;
    }
    match open_checked(&dir) {
        Ok(Ok((folder, db))) => Ok(Pins(vec![data, folder, db])),
        // Every refusal of a store that was already there is recorded (or says it could
        // not be): a non-exact result, and any error opening or checking it (READ_CONTROL
        // or FILE_READ_DATA denied, an unreadable side file, ...), whose reason it names.
        Ok(Err(why)) if existed => Err(refused(why, &record_refusal(data_dir))),
        Err(err) if existed => Err(refused(
            format!("the key store could not be opened or checked ({err})"),
            &record_refusal(data_dir),
        )),
        // The store this call just made: no refusal of an existing store to record.
        Ok(Err(why)) => Err(refused(why, "")),
        Err(err) => Err(err),
    }
}

/// Open and check the store folder, then secure its database and side files before
/// SQLite opens anything; `Ok(Err(why))` when it is not exactly owner-only.
fn open_checked(dir: &Path) -> std::io::Result<Result<(Pinned, Pinned), String>> {
    // A junction, symlink or file in place of the folder is refused. Only read: the folder
    // is never changed here.
    let folder = Pinned::open_readonly(dir, Kind::Dir)?;
    if let Err(why) = check(&folder, dir)? {
        return Ok(Err(why));
    }
    let path = dir.join(FILE);
    let db = Pinned::open(&path, Kind::File)?;
    db.make_exact()?;
    // Secured before SQLite opens anything; not held (SQLite deletes them), and inside the
    // pinned owner-only folder nobody else can replace them.
    for suffix in SIDE_FILES {
        let file = side(&path, suffix);
        if exists(&file)? {
            Pinned::open(&file, Kind::File)?.make_exact()?;
        }
    }
    Ok(Ok((folder, db)))
}

/// Make the store whole under a staging name, then give it its name (a rename never
/// replaces a folder that appeared meanwhile).
fn create(data_dir: &Path, dir: &Path) -> std::io::Result<()> {
    let staging = data_dir.join(format!("{DIR}.creating-{}", uuid::Uuid::new_v4().simple()));
    let made = (|| {
        let folder = Pinned::create(&staging, Kind::Dir)?;
        let db = Pinned::create(&staging.join(FILE), Kind::File)?;
        drop((db, folder));
        std::fs::rename(&staging, dir)
    })();
    if made.is_err() {
        // Only what this call made: an owner-only folder with at most an empty database.
        let _ = std::fs::remove_dir_all(&staging);
    }
    made
}

/// A store set aside by hand or by an earlier build of this branch (mcp-keys.untrusted-*).
fn set_aside_store(data_dir: &Path) -> std::io::Result<Option<PathBuf>> {
    for entry in std::fs::read_dir(data_dir)? {
        let entry = entry?;
        if entry
            .file_name()
            .to_string_lossy()
            .starts_with(&format!("{DIR}.untrusted-"))
        {
            return Ok(Some(entry.path()));
        }
    }
    Ok(None)
}

/// The folder reads back as this host made it, its database is there, and every database
/// or side file is owner-only (exact, or the one entry inherited from the folder);
/// `Ok(Err(why))` when it is not.
fn check(folder: &Pinned, dir: &Path) -> std::io::Result<Result<(), String>> {
    if folder.verdict()? != Verdict::Exact {
        return Ok(Err(format!(
            "the key store's permissions are not owner-only (the folder {} is not private \
                 to this user)",
            dir.display()
        )));
    }
    let path = dir.join(FILE);
    if !exists(&path)? {
        return Ok(Err(format!(
            "the key store is incomplete (the folder {} has no database)",
            dir.display()
        )));
    }
    let files =
        std::iter::once(path.clone()).chain(SIDE_FILES.iter().map(|suffix| side(&path, suffix)));
    for file in files {
        if !exists(&file)? {
            continue;
        }
        let Ok(pinned) = Pinned::open_readonly(&file, Kind::File) else {
            return Ok(Err(format!(
                "the key store is not owner-only ({} is a junction, symlink or folder)",
                file.display()
            )));
        };
        if pinned.verdict()? == Verdict::Other {
            return Ok(Err(format!(
                "the key store's permissions are not owner-only ({} is not private to this \
                     user)",
                file.display()
            )));
        }
    }
    Ok(Ok(()))
}

/// After SQLite's open: the pathnames still name the pinned folder and file.
pub(super) fn still_pinned(pins: &Pins, dir: &Path, path: &Path) -> std::io::Result<()> {
    let folder = Pinned::open_readonly(dir, Kind::Dir)?;
    let db = Pinned::open_readonly(path, Kind::File)?;
    if !folder.same_object(&pins.0[1]) || !db.same_object(&pins.0[2]) {
        return Err(std::io::Error::other(
            "the keyed-outcome store changed while it was opened",
        ));
    }
    Ok(())
}

#[cfg(test)]
pub(super) type Hook = Box<dyn FnMut(&Path)>;

#[cfg(test)]
thread_local! {
    /// Tests: runs on the opening thread after the checks, right before SQLite's open.
    pub(super) static BEFORE_SQLITE_OPEN: std::cell::RefCell<Option<Hook>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(super) fn before_sqlite_open(dir: &Path) {
    BEFORE_SQLITE_OPEN.with(|hook| {
        if let Some(hook) = hook.borrow_mut().as_mut() {
            hook(dir);
        }
    });
}
