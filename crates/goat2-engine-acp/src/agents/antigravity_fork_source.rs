//! A fork of a session that ran on another of the person's Antigravity accounts. Each account keeps
//! its sessions in its own profile, so the agent of the new account cannot see it: it gets a copy of
//! the conversation database for as long as the fork runs.
//!
//! The copy is made with `VACUUM INTO`, which reads one consistent state also while the other
//! account's agent has the database open. Any doubt is an error before the agent is asked, and the
//! host then forks with the thread's own text. Everything in this module blocks.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, PoisonError, mpsc};
use std::time::Duration;

use goat2_engine_api::ONE_OFF_SESSIONS_DIR;
use rusqlite::{Connection, OpenFlags};

use super::antigravity_disposable::{create_private, data_dir, identity, is_real_dir, read_mark};
use super::antigravity_transcript::is_valid_session_id;

/// The host waits 30 seconds for the whole fork, the agent's start included.
const COPY_TIMEOUT: Duration = Duration::from_secs(8);
const BUSY_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_BYTES: u64 = 256 * 1024 * 1024;
/// In the mark beside a copy. A host that stops during a fork leaves both, and the mark gives the copy
/// to the host's storage cleanup.
const COPY_MARK: &str = "goat-fork-copy\n";

/// Copies some fork is using, so two forks of one session never share one.
static IN_USE: LazyLock<Mutex<HashSet<PathBuf>>> = LazyLock::new(Mutex::default);

struct Claim(PathBuf);

impl Claim {
    fn new(database: &Path) -> Option<Self> {
        IN_USE
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(database.to_path_buf())
            .then(|| Self(database.to_path_buf()))
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        IN_USE
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.0);
    }
}

/// The copy in the new account's profile; dropping it removes the copy.
pub(super) struct ForkCopy {
    data: PathBuf,
    session: String,
    published: Option<(u64, u64)>,
    _claim: Claim,
}

impl ForkCopy {
    fn mark(&self) -> PathBuf {
        self.data.join(ONE_OFF_SESSIONS_DIR).join(&self.session)
    }
}

impl Drop for ForkCopy {
    fn drop(&mut self) {
        if let Some(id) = self.published {
            let database = database(&self.data, &self.session);
            if fs::symlink_metadata(&database).is_ok_and(|meta| identity(&meta) == id) {
                remove_database(&database);
            }
        }
        // What the agent wrote beside the copy still has the mark, for the host's cleanup.
        if fs::symlink_metadata(self.data.join("brain").join(&self.session)).is_err() {
            let _ = fs::remove_file(self.mark());
        }
    }
}

fn database(data: &Path, session: &str) -> PathBuf {
    data.join("conversations").join(format!("{session}.db"))
}

fn remove_database(database: &Path) {
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let mut path = database.as_os_str().to_owned();
        path.push(suffix);
        let _ = fs::remove_file(path);
    }
}

/// Give `target` a copy of `session` when exactly one of the other `profiles` has it. None: the target
/// has the session itself, or no profile has it (the agent then answers for itself).
pub(super) fn import(
    profiles: &[PathBuf],
    target: &Path,
    session: &str,
) -> Result<Option<ForkCopy>, &'static str> {
    let Some(data) = data_dir(target).filter(|_| is_valid_session_id(session)) else {
        return Ok(None);
    };
    let copy = database(&data, session);
    let claim = Claim::new(&copy);
    let mark = data.join(ONE_OFF_SESSIONS_DIR).join(session);
    let left_over = read_mark(&mark).as_deref() == Some(COPY_MARK);
    if fs::symlink_metadata(&copy).is_ok() && !left_over {
        return Ok(None);
    }
    let mut sources: Vec<PathBuf> = profiles
        .iter()
        .filter_map(|profile| data_dir(profile))
        .filter(|other| *other != data)
        .map(|other| database(&other, session))
        .filter(|path| fs::symlink_metadata(path).is_ok())
        .collect();
    sources.sort();
    sources.dedup();
    let source = match sources.as_slice() {
        [] => return Ok(None),
        [source] => source,
        _ => return Err("more than one account has this session"),
    };
    let claim = claim.ok_or("this session is being forked already")?;
    if !source.parent().is_some_and(is_real_dir)
        || !fs::symlink_metadata(source).is_ok_and(|meta| meta.is_file())
    {
        return Err("the session's file cannot be used");
    }
    let mut wal = source.as_os_str().to_owned();
    wal.push("-wal");
    let bytes: u64 = [source.as_path(), Path::new(&wal)]
        .iter()
        .filter_map(|path| Some(fs::symlink_metadata(path).ok()?.len()))
        .sum();
    if bytes > MAX_BYTES {
        return Err("the session is too large to copy");
    }

    const FAILED: &str = "the session could not be copied to this account";
    for folder in ["conversations", ONE_OFF_SESSIONS_DIR] {
        let folder = data.join(folder);
        let _ = fs::create_dir(&folder);
        if !is_real_dir(&folder) {
            return Err(FAILED);
        }
    }
    if left_over {
        remove_database(&copy);
    } else {
        create_private(&mark, COPY_MARK.as_bytes()).map_err(|_| FAILED)?;
    }
    // From here on, dropping this cleans up.
    let mut imported = ForkCopy {
        data,
        session: session.to_owned(),
        published: None,
        _claim: claim,
    };
    // The host's cleanup removes a file of this name if GOAT stops before the copy is done.
    let partial = copy.with_file_name(format!(".goat-reclaim-{}", uuid::Uuid::new_v4().simple()));
    let copied = create_private(&partial, b"")
        .ok()
        .and_then(|()| vacuum_into(source, &partial, COPY_TIMEOUT).ok())
        // A link never replaces a session that appeared meanwhile.
        .and_then(|()| fs::hard_link(&partial, &copy).ok())
        .and_then(|()| fs::symlink_metadata(&copy).ok());
    remove_database(&partial);
    imported.published = Some(identity(&copied.ok_or(FAILED)?));
    Ok(Some(imported))
}

fn vacuum_into(source: &Path, copy: &Path, timeout: Duration) -> rusqlite::Result<()> {
    let copy = copy
        .to_str()
        .ok_or_else(|| rusqlite::Error::InvalidPath(copy.to_path_buf()))?;
    let db = Connection::open_with_flags(
        source,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.busy_timeout(BUSY_TIMEOUT)?;
    let interrupt = db.get_interrupt_handle();
    let (done, wait) = mpsc::channel::<()>();
    let timer = std::thread::spawn(move || {
        // An interrupt between two statements has no effect, so it is repeated.
        let mut timeout = timeout;
        while wait.recv_timeout(timeout) == Err(mpsc::RecvTimeoutError::Timeout) {
            interrupt.interrupt();
            timeout = Duration::from_millis(10);
        }
    });
    let copied = db.execute("VACUUM INTO ?1", [copy]);
    drop(done);
    let _ = timer.join();
    copied.map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SESSION: &str = "5d2c7b1a-3e4f-4a6b-9c8d-1e2f3a4b5c6d";

    fn profile(root: &Path, name: &str) -> PathBuf {
        let profile = root.join(name);
        fs::create_dir_all(profile.join("antigravity-acp/conversations")).unwrap();
        profile
    }

    fn write_session(profile: &Path, body: &str) -> Connection {
        let db = Connection::open(database(&profile.join("antigravity-acp"), SESSION)).unwrap();
        db.execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE steps(body TEXT);")
            .unwrap();
        db.execute("INSERT INTO steps VALUES (?1)", [body]).unwrap();
        db
    }

    fn body(profile: &Path) -> String {
        Connection::open(database(&profile.join("antigravity-acp"), SESSION))
            .unwrap()
            .query_row("SELECT body FROM steps", [], |row| row.get(0))
            .unwrap()
    }

    fn left(profile: &Path) -> usize {
        ["conversations", ONE_OFF_SESSIONS_DIR]
            .iter()
            .filter_map(|folder| fs::read_dir(profile.join("antigravity-acp").join(folder)).ok())
            .map(Iterator::count)
            .sum()
    }

    /// The other account's agent has the database open and its last write is only in the log beside it.
    #[test]
    fn a_live_session_is_copied_and_the_copy_goes_with_the_fork() {
        let root = tempfile::tempdir().unwrap();
        let (first, second) = (profile(root.path(), "a"), profile(root.path(), "b"));
        let live = write_session(&first, "hello");
        let profiles = [first.clone(), second.clone()];
        let copy = import(&profiles, &second, SESSION)
            .unwrap()
            .expect("a copy");
        assert_eq!(body(&second), "hello");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(database(&second.join("antigravity-acp"), SESSION))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        assert!(
            import(&profiles, &second, SESSION).is_err(),
            "a second fork must not share the copy"
        );
        drop(copy);
        assert_eq!(left(&second), 0);
        drop(live);
        assert_eq!(body(&first), "hello");
    }

    #[test]
    fn only_a_session_of_exactly_one_other_account_is_copied() {
        let root = tempfile::tempdir().unwrap();
        let names = ["a", "b", "c"].map(|name| profile(root.path(), name));
        assert!(import(&names, &names[1], SESSION).unwrap().is_none());
        drop(write_session(&names[0], "a"));
        assert!(
            import(&names, &names[0], SESSION).unwrap().is_none(),
            "it has the session itself"
        );
        assert!(import(&names, &names[1], "../x").unwrap().is_none());
        drop(write_session(&names[2], "c"));
        assert!(import(&names, &names[1], SESSION).is_err());
        assert_eq!(left(&names[1]), 0);
        assert_eq!(body(&names[0]), "a");
    }

    /// A host that stopped during a fork left its copy; the next fork must not use the old state.
    #[test]
    fn a_copy_left_by_a_crash_is_replaced() {
        let root = tempfile::tempdir().unwrap();
        let (first, second) = (profile(root.path(), "a"), profile(root.path(), "b"));
        drop(write_session(&first, "new"));
        drop(write_session(&second, "old"));
        let marks = second.join("antigravity-acp").join(ONE_OFF_SESSIONS_DIR);
        fs::create_dir(&marks).unwrap();
        fs::write(marks.join(SESSION), COPY_MARK).unwrap();
        let copy = import(&[first, second.clone()], &second, SESSION).unwrap();
        assert_eq!(body(&second), "new");
        drop(copy);
        assert_eq!(left(&second), 0);
    }

    #[test]
    fn a_copy_that_takes_too_long_is_given_up() {
        let root = tempfile::tempdir().unwrap();
        let first = profile(root.path(), "a");
        let db = write_session(&first, "x");
        db.execute_batch(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<200000) INSERT INTO steps SELECT hex(randomblob(200)) FROM n;",
        )
        .unwrap();
        let source = database(&first.join("antigravity-acp"), SESSION);
        let copied = vacuum_into(&source, &root.path().join("copy"), Duration::ZERO);
        assert!(copied.is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_session_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let names = ["a", "b"].map(|name| profile(root.path(), name));
        let real = root.path().join("elsewhere.db");
        fs::write(&real, "x").unwrap();
        std::os::unix::fs::symlink(&real, database(&names[0].join("antigravity-acp"), SESSION))
            .unwrap();
        assert!(import(&names, &names[1], SESSION).is_err());
        assert_eq!(left(&names[1]), 0);
    }
}
