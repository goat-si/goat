//! What a repair recognises, refuses and undoes. The start that follows it: tests/launch_hardening.rs.

use super::*;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

/// A scratch folder of one test, removed with it.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("goat2-rebuild-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        Self(dir.canonicalize().unwrap())
    }

    fn file(&self, name: &str) -> PathBuf {
        let path = self.0.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, name).unwrap();
        path
    }

    /// Names of the files in the only backup of `home`.
    fn backup(&self, home: &str) -> Vec<String> {
        let root = self.0.join(home).join(BACKUP_FOLDER);
        let Ok(runs) = std::fs::read_dir(root) else {
            return Vec::new();
        };
        let runs: Vec<_> = runs.flatten().collect();
        assert!(runs.len() <= 1, "{runs:?}");
        let mut names: Vec<String> = (runs.iter())
            .flat_map(|run| std::fs::read_dir(run.path()).unwrap().flatten())
            .map(|file| file.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn later() -> SystemTime {
    SystemTime::now() + Duration::from_secs(5)
}

#[test]
fn reads_the_damaged_database_from_what_codex_prints() {
    let open = |db: &str, code: &str| {
        format!(
            "Error: failed to initialize sqlite state runtime under /h: failed to open {db} DB at /h x/{db}_1.sqlite: error returned from database: {code}"
        )
    };
    for (stderr, path) in [
        (open("state", "(code: 26) file is not a database"), Some("/h x/state_1.sqlite")),
        (open("queue", "(code: 11) database disk image is malformed"), Some("/h x/queue_1.sqlite")),
        // Codex's own verdict; the error after it can hide the code.
        (
            "warn\nCodex local database at /h/goals_1.sqlite appears damaged. Moving it\nError: failed to open goals DB at /h/goals_1.sqlite: File exists (os error 17)".into(),
            Some("/h/goals_1.sqlite"),
        ),
        // A busy, full or forbidden database is not a damaged one.
        (open("state", "(code: 5) database is locked"), None),
        (open("state", "(code: 13) database or disk is full"), None),
        ("Error: failed to open state DB at /h/state_5.sqlite: Permission denied".into(), None),
        ("file is not a database (code: 26)".into(), None),
        (String::new(), None),
    ] {
        assert_eq!(damaged_database(&stderr), path.map(PathBuf::from), "{stderr}");
    }
}

#[test]
fn anything_but_an_idle_database_of_this_home_is_refused() {
    let s = Scratch::new();
    let home = [s.0.join("home")];
    let old = SystemTime::now() - Duration::from_secs(60);
    let db = s.file("home/state_5.sqlite");
    // Written after the failed start: a live Codex, or one that was already rebuilt.
    assert!(!repair(&db, &home, old).unwrap());
    let elsewhere = s.file("other/state_5.sqlite");
    assert!(!repair(&elsewhere, &home, later()).unwrap());
    let not_a_database = s.file("home/auth.json");
    assert!(!repair(&not_a_database, &home, later()).unwrap());
    assert!(!repair(Path::new("state_5.sqlite"), &home, later()).unwrap());
    // A link out of the home, and a second name on the same file.
    let link = s.0.join("home/logs_2.sqlite");
    std::os::unix::fs::symlink(&elsewhere, &link).unwrap();
    assert!(!repair(&link, &home, later()).unwrap());
    let twin = s.file("home/goals_1.sqlite");
    std::fs::hard_link(&twin, s.0.join("other/goals_1.sqlite")).unwrap();
    assert!(!repair(&twin, &home, later()).unwrap());
    for path in [&db, &elsewhere, &not_a_database, &link, &twin] {
        assert!(path.exists(), "{path:?}");
    }
    assert!(s.backup("home").is_empty());
}

/// A busy Codex changes only the log file.
#[test]
fn a_log_file_written_after_the_start_refuses_the_repair() {
    let s = Scratch::new();
    let db = s.file("home/state_5.sqlite");
    let wal = s.file("home/state_5.sqlite-wal");
    let spawned = SystemTime::now();
    let times = |at| std::fs::FileTimes::new().set_modified(at);
    let set = |path: &Path, at| {
        let file = std::fs::File::options().write(true).open(path).unwrap();
        file.set_times(times(at)).unwrap();
    };
    set(&db, spawned - Duration::from_secs(60));
    set(&wal, spawned + Duration::from_secs(1));
    assert!(!repair(&db, &[s.0.join("home")], spawned).unwrap());
    // A refusal is not the one repair.
    set(&wal, spawned - Duration::from_secs(1));
    assert!(repair(&db, &[s.0.join("home")], spawned).unwrap());
    assert_eq!(s.backup("home"), ["state_5.sqlite", "state_5.sqlite-wal"]);
}

/// An overlay home names the shared home's file through a link: the file is repaired there, and
/// the link stays for the new one.
#[test]
fn an_overlay_link_repairs_the_shared_file_and_stays() {
    let s = Scratch::new();
    let db = s.file("shared/state_5.sqlite");
    let link = s.0.join("overlay/state_5.sqlite");
    std::fs::create_dir(s.0.join("overlay")).unwrap();
    std::os::unix::fs::symlink(&db, &link).unwrap();
    let folders = [s.0.join("shared"), s.0.join("overlay")];
    let spawned = later();
    assert!(repair(&link, &folders, spawned).unwrap());
    assert_eq!(std::fs::read_link(&link).unwrap(), db);
    assert!(!db.exists());
    assert_eq!(s.backup("shared"), ["state_5.sqlite"]);
    // Once per database: a start that began before the repair only starts again, a later one
    // fails with Codex's own error.
    assert!(!repair(&link, &folders, spawned).unwrap());
    // discipline-allow: test-wall-clock a start time 60 s in the past, no deadline to race
    assert!(repair(&link, &folders, SystemTime::now() - Duration::from_secs(60)).unwrap());
    assert_eq!(s.backup("shared"), ["state_5.sqlite"]);
}

/// A move that fails puts back what was moved, and the backup stays private.
#[test]
fn a_failed_move_puts_the_files_back() {
    use std::os::unix::fs::PermissionsExt;
    let s = Scratch::new();
    let wal = s.file("home/state_5.sqlite-wal");
    let missing = s.0.join("home/state_5.sqlite");
    let sidecars = ["-wal", "-shm"].map(|suffix| with_suffix(&missing, suffix));
    assert!(move_away(&missing, &sidecars).is_err());
    assert_eq!(
        std::fs::read_to_string(&wal).unwrap(),
        "home/state_5.sqlite-wal"
    );
    assert!(s.backup("home").is_empty());
    let root = s.0.join("home").join(BACKUP_FOLDER);
    let mode = std::fs::metadata(&root).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700);
}

/// A link in place of the backup folder is never followed.
#[test]
fn a_linked_backup_folder_is_refused() {
    let s = Scratch::new();
    let db = s.file("home/state_5.sqlite");
    std::fs::create_dir(s.0.join("other")).unwrap();
    std::os::unix::fs::symlink(s.0.join("other"), s.0.join("home").join(BACKUP_FOLDER)).unwrap();
    assert!(repair(&db, &[s.0.join("home")], later()).is_err());
    assert!(db.exists());
}
