use super::{DIR, FILE};
use goat2_host_kit::owner_acl::{Kind, Pinned, Verdict, WrongObject, is_transient_lock};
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
/// exists the store is refused even if its permissions read as exact again. The one exception is a
/// refusal that is proven false ([refusal_was_false]).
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

/// Another program holds a store file right now. That says nothing about who may read it, so it
/// is no refusal: nothing is recorded, and the next keyed call or start opens the store again.
fn in_use(err: std::io::Error) -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::ResourceBusy,
        format!(
            "another program is using the key store ({err}), so this keyed MCP call is refused. \
                 GOAT opens the store again on the next one"
        ),
    )
}

pub(super) fn private_store(data_dir: &Path) -> std::io::Result<Pins> {
    // The data dir itself must be a real folder: a junction's target is not what is checked.
    let data = Pinned::open_readonly(data_dir, Kind::Dir)?;
    let dir = data_dir.join(DIR);
    // A recorded refusal holds before anything in mcp-keys is opened, whatever the store's
    // permissions read now, and also with no mcp-keys folder (it may have been moved while
    // the marker stayed): only the full reset clears it, or the proof that nobody else could ever
    // reach the store that was refused.
    let marker = data_dir.join(MARKER);
    if exists(&marker)? && !lift_false_refusal(&marker, &dir) {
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
        Err(err) if is_transient_lock(&err) => Err(in_use(err)),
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

/// Removes the marker of a refusal that is proven false; false when the refusal holds.
fn lift_false_refusal(marker: &Path, dir: &Path) -> bool {
    match refusal_was_false(marker, dir) {
        Ok(true) => {}
        Ok(false) => return false,
        Err(err) => {
            tracing::warn!(%err, "a recorded refusal of the key store could not be checked again");
            return false;
        }
    }
    // Before anything in the store changes: once a file is made exact the proof is gone.
    if let Err(err) = std::fs::remove_file(marker) {
        tracing::warn!(%err, "a false refusal of the key store could not be removed");
        return false;
    }
    tracing::info!("the key store was refused by mistake and is used again: it was always private");
    true
}

/// Whether the recorded refusal was a mistake of an older build (#7004), which refused side files
/// that only this user could reach. True only when all of this holds:
/// - the store passes today's checks, and one of its files has a shape older builds refused, so
///   the marker is explained;
/// - nothing in the store changed since the marker was written, so what is checked now is what was
///   refused then. A store that others could reach and whose permissions were repaired later did
///   change: handles opened while it was open to them may survive, so it stays refused. The proof
///   is the volume's change numbers, which nobody can set back ([Pinned::change_number]), and the
///   change times, which also show a file removed from the folder. Those times move in ticks of a
///   few milliseconds, so a change in the marker's own tick counts as a later one;
/// - the marker itself is private and unchanged since it was made.
fn refusal_was_false(marker: &Path, dir: &Path) -> std::io::Result<bool> {
    let marker = Pinned::open_readonly(marker, Kind::File)?;
    let (refused_at, marker_changed) = marker.times()?;
    let Some(refused_number) = marker.change_number()? else {
        return Ok(false);
    };
    if marker.verdict()? != Verdict::Exact || marker_changed != refused_at {
        return Ok(false);
    }
    let unchanged = |pinned: &Pinned| -> std::io::Result<bool> {
        let number = pinned.change_number()?;
        Ok(number.is_some_and(|number| number < refused_number) && pinned.times()?.1 < refused_at)
    };
    // Every pin is held until the end, so no file is swapped for one that was looked at before.
    let folder = Pinned::open_readonly(dir, Kind::Dir)?;
    if folder.verdict()? != Verdict::Exact || !unchanged(&folder)? {
        return Ok(false);
    }
    let path = dir.join(FILE);
    let mut files = vec![Pinned::open_readonly(&path, Kind::File)?];
    for suffix in SIDE_FILES {
        match Pinned::open_readonly(&side(&path, suffix), Kind::File) {
            Ok(pinned) => files.push(pinned),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
    }
    let mut explained = false;
    for (index, pinned) in files.iter().enumerate() {
        if !is_private(pinned, index > 0)? || !unchanged(pinned)? {
            return Ok(false);
        }
        explained |= pinned.verdict()? == Verdict::Other;
    }
    Ok(explained)
}

/// Open and check the store folder, its database and its side files, then make the files exact
/// before SQLite opens anything; `Ok(Err(why))` when one of them is not owner-only (nothing is
/// changed then).
fn open_checked(dir: &Path) -> std::io::Result<Result<(Pinned, Pinned), String>> {
    // A junction, symlink or file in place of the folder is refused. Only read: the folder
    // is never changed here.
    let folder = Pinned::open_readonly(dir, Kind::Dir)?;
    if folder.verdict()? != Verdict::Exact {
        log_acl(&folder, dir);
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
    let _checked_db = match check_file(&path, false)? {
        Ok(pinned) => pinned,
        Err(why) => return Ok(Err(why)),
    };
    let mut sides = Vec::new();
    for suffix in SIDE_FILES {
        let file = side(&path, suffix);
        match check_file(&file, true) {
            Ok(Ok(pinned)) => sides.push((file, pinned)),
            Ok(Err(why)) => return Ok(Err(why)),
            // Not there (or SQLite in another process just removed it).
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
    }
    // The checking pins are still held, so each path still names the file that was checked.
    let db = Pinned::open(&path, Kind::File)?;
    db.make_exact()?;
    for (file, _checked) in &sides {
        Pinned::open(file, Kind::File)?.make_exact()?;
    }
    // Only the folder and the database stay pinned: SQLite has to delete its side files, and
    // inside the pinned owner-only folder nobody else can replace them.
    Ok(Ok((folder, db)))
}

/// Whether one store file is this user's alone: exact, the one entry inherited from the folder, or
/// another shape that names nobody else. A side file may be owned by Administrators: SQLite makes it
/// with the process's default owner, which is that group when GOAT runs elevated. GOAT makes the
/// database itself, always with this user as the owner. The folder was found exact before.
fn is_private(pinned: &Pinned, side_file: bool) -> std::io::Result<bool> {
    Ok(pinned.verdict()? != Verdict::Other
        || match side_file {
            true => pinned.is_owner_only_file_of_user_or_admins()?,
            false => pinned.is_strictly_owner_only_file()?,
        })
}

/// Pin one store file and check that it [is_private]; `Ok(Err(why))` when it is not.
fn check_file(file: &Path, side_file: bool) -> std::io::Result<Result<Pinned, String>> {
    let pinned = match Pinned::open_readonly(file, Kind::File) {
        Ok(pinned) => pinned,
        Err(err) if WrongObject::is(&err) => {
            return Ok(Err(format!(
                "the key store is not owner-only ({} is a junction, symlink or folder)",
                file.display()
            )));
        }
        Err(err) => {
            if err.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!(file = %file.display(), %err, "a key store file could not be opened");
            }
            return Err(err);
        }
    };
    if !is_private(&pinned, side_file)? {
        log_acl(&pinned, file);
        return Ok(Err(format!(
            "the key store's permissions are not owner-only ({} is not private to this \
                 user)",
            file.display()
        )));
    }
    Ok(Ok(pinned))
}

/// The entries behind a refusal, for the log (account SIDs and access bits, no file content).
fn log_acl(pinned: &Pinned, path: &Path) {
    let acl = pinned
        .describe_acl()
        .unwrap_or_else(|err| format!("unreadable ({err})"));
    tracing::warn!(path = %path.display(), %acl, "the key store is not owner-only");
}

/// Make the side files SQLite has just created exact, owner included (an elevated process's new
/// files belong to Administrators). A file that lets anyone else in is not SQLite's: the store is refused, and that is
/// recorded like every other refusal of its permissions.
pub(super) fn secure_new_side_files(data_dir: &Path, path: &Path) -> std::io::Result<()> {
    for suffix in SIDE_FILES {
        let file = side(path, suffix);
        match secure_new_side_file(&file) {
            Ok(true) => {}
            Ok(false) => {
                return Err(refused(
                    format!(
                        "the key store's permissions are not owner-only ({} is not private to \
                             this user)",
                        file.display()
                    ),
                    &record_refusal(data_dir),
                ));
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            // It keeps the one entry inherited from the pinned folder.
            Err(err) if is_transient_lock(&err) => {
                tracing::warn!(file = %file.display(), %err, "a new key store file keeps its inherited permissions");
            }
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

/// False when the file is not this user's alone; it is not changed then.
fn secure_new_side_file(file: &Path) -> std::io::Result<bool> {
    let pinned = Pinned::open(file, Kind::File)?;
    if !pinned.is_owner_only_file_of_user_or_admins()? {
        log_acl(&pinned, file);
        return Ok(false);
    }
    pinned.make_exact()?;
    Ok(true)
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
