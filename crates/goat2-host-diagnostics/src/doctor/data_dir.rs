//! The doctor's checks of the data folder: who may change it, and the state of its databases. Nothing is opened
//! for writing, and SQLite is only asked about a database no host has open.

use std::path::{Path, PathBuf};

use super::{Area, Check, Status};

/// A write-ahead log this large was not folded into its database for a long time.
const LARGE_WAL_BYTES: u64 = 256 * 1024 * 1024;
/// A database larger than this is not read through: the doctor answers in seconds.
const MAX_READ_BYTES: u64 = 512 * 1024 * 1024;
const SQLITE_MAGIC: &[u8] = b"SQLite format 3\0";

/// Reads a database at rest through and says what is wrong with it: None when nothing is.
pub type ReadThrough<'a> = &'a dyn Fn(&Path) -> Result<Option<String>, String>;

fn check(id: &str, status: Status, summary: String) -> Check {
    Check::new(Area::Host, id, status, summary)
}

/// Whether the data folder is there, is this user's, and lets nobody else change it: the host refuses to write its
/// sign-in token into one that does.
pub fn folder(data_dir: &Path, shown: &str) -> Check {
    let id = "host.dataDir";
    let meta = match std::fs::metadata(data_dir) {
        Ok(meta) if meta.is_dir() => meta,
        Ok(_) => {
            return check(id, Status::Fail, format!("{shown} is not a folder."))
                .fix("Move the file away, or name the data folder with --data-dir.");
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return check(
                id,
                Status::Warn,
                format!("There is no data folder at {shown}."),
            )
            .fix("Start GOAT once, or name the data folder with --data-dir.");
        }
        Err(error) => {
            return check(
                id,
                Status::Fail,
                format!("{shown} cannot be read: {error}."),
            )
            .fix("Give your account access to it.");
        }
    };
    match foreign_access(data_dir, &meta, shown) {
        Ok(Some((summary, fix))) => check(id, Status::Fail, summary).fix(fix),
        Err(error) => check(
            id,
            Status::Skipped,
            format!("Who else can change {shown} could not be read: {error}."),
        ),
        Ok(None) => check(
            id,
            Status::Ok,
            format!("{shown} belongs to you and only you can change it."),
        ),
    }
}

/// `path` as one word of a shell command, its `~/` still the home folder.
pub fn shell_word(path: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "/._-+@~".contains(c);
    if path.chars().all(plain) {
        return path.to_owned();
    }
    let (home, rest) = match path.strip_prefix("~/") {
        Some(rest) => ("~/", rest),
        None => ("", path),
    };
    format!("{home}'{}'", rest.replace('\'', "'\\''"))
}

/// What is wrong and its fix, when someone else owns or may change `path`.
type ForeignAccess = std::io::Result<Option<(String, String)>>;

#[cfg(unix)]
fn foreign_access(_path: &Path, meta: &std::fs::Metadata, shown: &str) -> ForeignAccess {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: geteuid has no preconditions.
    let me = unsafe { libc::geteuid() };
    if meta.uid() != me {
        return Ok(Some(if me == 0 {
            (
                format!("{shown} belongs to another account, and this command runs as root."),
                "Run it as yourself, without sudo.".to_owned(),
            )
        } else {
            (
                format!("{shown} belongs to another account, so GOAT cannot change it."),
                format!("sudo chown -R \"$(id -un)\" {}", shell_word(shown)),
            )
        }));
    }
    Ok((meta.mode() & 0o022 != 0).then(|| {
        (
            format!("Other accounts on this machine can change {shown}."),
            format!("chmod go-w {}", shell_word(shown)),
        )
    }))
}

#[cfg(windows)]
fn foreign_access(path: &Path, meta: &std::fs::Metadata, shown: &str) -> ForeignAccess {
    use goat2_engine_api::owner_acl::{Kind, Pinned};
    let kind = if meta.is_dir() { Kind::Dir } else { Kind::File };
    // The account itself stays out of the report, which a person may send on.
    let writer = Pinned::open_readonly(path, kind)?.foreign_writer()?;
    Ok(writer.map(|_| {
        (
            format!("Another account or group on this PC can change {shown}."),
            format!(
                "In its Properties > Security > Advanced, turn off inheritance, then leave only your account, SYSTEM and Administrators with write access to {shown}."
            ),
        )
    }))
}

/// The databases directly in the data folder.
fn databases(data_dir: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(data_dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|ext| ext == "sqlite" || ext == "sqlite3")
                && std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file())
        })
        .collect();
    found.sort();
    found
}

/// The file SQLite keeps beside `database`.
fn beside(database: &Path, suffix: &str) -> PathBuf {
    let mut name = database.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

fn size(path: &Path) -> u64 {
    std::fs::metadata(path).map_or(0, |meta| meta.len())
}

/// One check per database with a problem, else one for all of them. `at_rest`: no host has them open.
pub fn database_checks(
    data_dir: &Path,
    at_rest: bool,
    read_through: ReadThrough<'_>,
) -> Vec<Check> {
    let all = databases(data_dir);
    let (mut bytes, mut logs, mut read) = (0, 0, 0);
    let mut checks = Vec::new();
    for database in &all {
        let name = database
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let (own, log) = (size(database), size(&beside(database, "-wal")));
        bytes += own;
        logs += log;
        let quiet = at_rest && log == 0 && own <= MAX_READ_BYTES;
        let problem = damage(database, &name)
            .or_else(|| (log > LARGE_WAL_BYTES).then(|| large_log(&name, log)))
            .or_else(|| {
                if !quiet || own == 0 {
                    return None;
                }
                read += 1;
                let said = read_through(database).unwrap_or_else(Some)?;
                Some(damaged(&name, &said))
            });
        if let Some((status, summary, fix)) = problem {
            let id = format!("databases.{name}");
            checks.push(Check::new(Area::Databases, id, status, summary).fix(fix));
        }
    }
    if checks.is_empty() {
        let depth = if at_rest {
            format!("{read} read through without an error.")
        } else {
            "Quit GOAT and run this again to have them read through too.".to_owned()
        };
        let summary = if all.is_empty() {
            "There are no databases yet.".to_owned()
        } else {
            format!(
                "{} databases, {} and {} of write-ahead logs. {depth}",
                all.len(),
                megabytes(bytes),
                megabytes(logs)
            )
        };
        checks.push(Check::new(
            Area::Databases,
            "databases",
            Status::Ok,
            summary,
        ));
    }
    checks
}

type Problem = (Status, String, String);

/// What the files themselves show: another owner, no access, or something that is no database.
fn damage(database: &Path, name: &str) -> Option<Problem> {
    use std::io::Read;
    for file in ["", "-wal", "-shm"].map(|suffix| beside(database, suffix)) {
        let Ok(meta) = std::fs::metadata(&file) else {
            continue;
        };
        let shown = file.file_name().unwrap_or_default().to_string_lossy();
        #[cfg(unix)]
        if let Ok(Some((summary, _))) = foreign_access(&file, &meta, &shown) {
            use std::os::unix::fs::MetadataExt;
            // SAFETY: geteuid has no preconditions.
            if meta.uid() != unsafe { libc::geteuid() } {
                let fix = "Give the whole data folder back to your account: sudo chown -R \"$(id -un)\" followed by the folder above.";
                return Some((Status::Fail, summary, fix.to_owned()));
            }
        }
        if meta.permissions().readonly() {
            return Some((
                Status::Fail,
                format!("{shown} is read-only, so GOAT cannot save into it."),
                "Make the file writable for your account.".to_owned(),
            ));
        }
    }
    let mut head = Vec::new();
    let opened = std::fs::File::open(database)
        .and_then(|file| file.take(SQLITE_MAGIC.len() as u64).read_to_end(&mut head));
    match opened {
        Err(error) => Some((
            Status::Fail,
            format!("{name} cannot be read: {error}."),
            "Give your account access to the file.".to_owned(),
        )),
        // An empty file is a database nothing was written to yet.
        Ok(0) => None,
        Ok(_) if head != SQLITE_MAGIC => Some(damaged(name, "it is not a database")),
        Ok(_) => None,
    }
}

fn large_log(name: &str, log: u64) -> Problem {
    (
        Status::Warn,
        format!(
            "{name} has {} waiting in its write-ahead log.",
            megabytes(log)
        ),
        "Quit GOAT and start it again, which folds the log into the database.".to_owned(),
    )
}

fn damaged(name: &str, said: &str) -> Problem {
    // SQLite starts with a heading: "*** in database main ***".
    let line = (said.lines().map(str::trim))
        .find(|line| !line.is_empty() && !line.starts_with("***"))
        .unwrap_or(said);
    // The thread index is made from the thread folders. The others hold what only they know.
    let fix = if name == "cards.sqlite" {
        "Quit GOAT and run goat2 doctor --reindex-threads, which builds it again from your threads."
    } else {
        "Quit GOAT, copy the file somewhere safe, and send a problem report before you change it."
    };
    (
        Status::Fail,
        format!("{name} is damaged: {line}."),
        fix.to_owned(),
    )
}

/// A size for a person.
pub fn megabytes(bytes: u64) -> String {
    match bytes {
        0 => "0 MB".to_owned(),
        1..1_000_000 => "under 1 MB".to_owned(),
        1_000_000..1_000_000_000 => format!("{} MB", bytes / 1_000_000),
        _ => format!("{:.1} GB", bytes as f64 / 1e9),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sound(_: &Path) -> Result<Option<String>, String> {
        Ok(None)
    }

    fn write(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn database(dir: &Path, name: &str) -> PathBuf {
        write(dir, name, &[SQLITE_MAGIC, &[0; 100]].concat())
    }

    #[test]
    fn sound_databases_are_one_line() {
        let dir = tempfile::tempdir().unwrap();
        database(dir.path(), "cards.sqlite");
        database(dir.path(), "usage.sqlite3");
        write(dir.path(), "new.sqlite", b"");
        write(dir.path(), "notes.txt", b"not a database");
        let checks = database_checks(dir.path(), true, &sound);
        assert_eq!(checks.len(), 1, "{checks:?}");
        assert_eq!(checks[0].status, Status::Ok);
        assert!(checks[0].summary.starts_with("3 databases"), "{checks:?}");
        assert!(checks[0].summary.contains("2 read through"), "{checks:?}");
    }

    #[test]
    fn a_damaged_database_names_its_own_way_back() {
        let dir = tempfile::tempdir().unwrap();
        database(dir.path(), "cards.sqlite");
        write(dir.path(), "scheduled-tasks.sqlite", b"plain text, not one");
        let bad = |path: &Path| {
            assert!(path.ends_with("cards.sqlite"), "{path:?}");
            Ok(Some(
                "*** in database main ***\nrow 3 missing from index\nmore".to_owned(),
            ))
        };
        let checks = database_checks(dir.path(), true, &bad);
        let by = |id: &str| checks.iter().find(|c| c.id == id).unwrap();
        let cards = by("databases.cards.sqlite");
        assert_eq!(cards.status, Status::Fail);
        assert!(cards.summary.ends_with("row 3 missing from index."));
        assert!(cards.fix.as_deref().unwrap().contains("--reindex-threads"));
        let tasks = by("databases.scheduled-tasks.sqlite");
        assert_eq!(tasks.status, Status::Fail);
        assert!(!tasks.fix.as_deref().unwrap().contains("--reindex-threads"));
    }

    /// SQLite would write -shm and -wal beside a database in use or one with a log left over.
    #[test]
    fn a_database_in_use_is_never_opened() {
        let dir = tempfile::tempdir().unwrap();
        let path = database(dir.path(), "cards.sqlite");
        let never = |_: &Path| -> Result<Option<String>, String> { panic!("opened") };
        let checks = database_checks(dir.path(), false, &never);
        assert_eq!(checks[0].status, Status::Ok);
        write(dir.path(), "cards.sqlite-wal", b"log");
        database_checks(dir.path(), true, &never);

        let log = std::fs::File::create(beside(&path, "-wal")).unwrap();
        log.set_len(LARGE_WAL_BYTES + 1).unwrap();
        let checks = database_checks(dir.path(), false, &never);
        assert_eq!(checks[0].status, Status::Warn, "{checks:?}");
    }

    #[test]
    fn a_path_is_one_word_of_the_command_shown() {
        assert_eq!(shell_word("~/.goat2"), "~/.goat2");
        assert_eq!(shell_word("~/my data"), "~/'my data'");
        assert_eq!(shell_word("/a/it's"), "'/a/it'\\''s'");
    }

    #[test]
    fn a_missing_folder_or_a_file_in_its_place_is_said() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(folder(&dir.path().join("none"), "x").status, Status::Warn);
        let file = write(dir.path(), "file", b"");
        assert_eq!(folder(&file, "x").status, Status::Fail);
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_others_can_change_fails_with_the_command_that_fixes_it() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let mode = |m| std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(m));
        mode(0o755).unwrap();
        assert_eq!(folder(dir.path(), "~/.goat2").status, Status::Ok);
        mode(0o775).unwrap();
        let check = folder(dir.path(), "~/.goat2");
        assert_eq!(check.status, Status::Fail);
        assert_eq!(check.fix.as_deref(), Some("chmod go-w ~/.goat2"));
    }

    #[cfg(unix)]
    #[test]
    fn a_read_only_database_fails() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = database(dir.path(), "cards.sqlite");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o444)).unwrap();
        let checks = database_checks(dir.path(), true, &sound);
        assert_eq!(checks[0].status, Status::Fail);
        assert!(checks[0].summary.contains("read-only"), "{checks:?}");
    }
}
