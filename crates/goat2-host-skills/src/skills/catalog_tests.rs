//! The kept skill catalog and its watcher, on real folders.

use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use super::scan::{RootKey, SkillLayout};
use super::*;

fn write(root: &Path, folder: &str, description: &str) {
    fs::create_dir_all(root.join(folder)).unwrap();
    fs::write(
        root.join(folder).join("SKILL.md"),
        format!("---\nname: {folder}\ndescription: {description}\n---\nbody"),
    )
    .unwrap();
}

/// Makes every file of a root look written a minute ago, so the catalog may keep it.
fn wait_until_settled() {
    // The change time cannot be set, so the settle time has to pass.
    // discipline-allow: test-fixed-sleep the kernel sets a file's change time, so it has to pass
    std::thread::sleep(Duration::from_millis(2100));
}

struct Fixture {
    dir: tempfile::TempDir,
    skills: GlobalSkills,
    told: Arc<AtomicU64>,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("project/.agents/skills")).unwrap();
        let skills = GlobalSkills::for_data_dir(&dir.path().join("data"));
        let told = Arc::new(AtomicU64::new(0));
        let count = told.clone();
        skills.on_change(move || {
            count.fetch_add(1, Ordering::SeqCst);
        });
        Self { dir, skills, told }
    }

    fn project(&self) -> PathBuf {
        self.dir.path().join("project")
    }

    fn root(&self) -> PathBuf {
        self.project().join(".agents/skills")
    }

    fn list(&self) -> Vec<(String, Option<String>)> {
        self.skills
            .list_unified(&SkillListOptions {
                cwd: Some(&self.project()),
                ..SkillListOptions::default()
            })
            .skills
            .into_iter()
            .map(|s| (s.name, s.description))
            .collect()
    }

    fn told(&self) -> u64 {
        self.told.load(Ordering::SeqCst)
    }

    /// Waits until the watcher told `n` changes, without listing.
    fn wait_told(&self, n: u64) {
        let until = Instant::now() + Duration::from_secs(20);
        while self.told() < n {
            // discipline-allow: test-wall-clock the bound of a poll
            assert!(Instant::now() < until, "told {} of {n}", self.told());
            // discipline-allow: test-fixed-sleep a poll with a deadline
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Waits until the watcher has nothing left to do.
    fn wait_quiet(&self) -> u64 {
        let wakeups = || self.skills.catalog.kept.wakeups.load(Ordering::SeqCst);
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            let before = wakeups();
            // discipline-allow: test-fixed-sleep proving that nothing happens needs a time in which it could
            std::thread::sleep(Duration::from_millis(700));
            if wakeups() == before {
                return before;
            }
            // discipline-allow: test-wall-clock the bound of a poll
            assert!(Instant::now() < until, "the watcher never rests");
        }
    }
}

fn named(name: &str, description: &str) -> (String, Option<String>) {
    (name.to_owned(), Some(description.to_owned()))
}

#[test]
fn an_unchanged_root_is_read_once() {
    let f = Fixture::new();
    write(&f.root(), "one", "first");
    write(&f.root(), "two", "second");
    wait_until_settled();
    let first = f.list();
    f.wait_quiet();
    let scans = || f.skills.catalog.kept.scans.load(Ordering::SeqCst);
    let key = RootKey {
        path: f.root(),
        confinement: Some(f.project().canonicalize().unwrap()),
        layout: SkillLayout::NESTED,
        ..RootKey::default()
    };
    assert_eq!(f.skills.catalog.kept.folders(&key).len(), 2);
    let missing = 5; // The other workspace roots and the data folder's do not exist.
    let before = scans();
    for _ in 0..10 {
        assert_eq!(f.list(), first);
    }
    assert_eq!(
        scans() - before,
        10 * missing,
        "only roots that are not there"
    );
}

#[test]
fn a_listing_right_after_a_write_has_it() {
    let f = Fixture::new();
    write(&f.root(), "one", "aaaa");
    for n in 0..50 {
        // Same size, often within one tick of the file system's clock.
        let text = format!("{n:04}");
        write(&f.root(), "one", &text);
        assert_eq!(f.list(), [named("one", &text)]);
    }
    fs::remove_dir_all(f.root().join("one")).unwrap();
    assert!(f.list().is_empty());
}

#[test]
fn added_edited_and_removed_skills_are_told_without_a_listing() {
    let f = Fixture::new();
    write(&f.root(), "one", "first");
    assert_eq!(f.list(), [named("one", "first")]);
    f.wait_quiet();
    assert_eq!(f.told(), 0, "nothing changed yet");

    write(&f.root(), "two", "second");
    f.wait_told(1);
    f.wait_quiet();
    let told = f.told();
    write(&f.root(), "two", "edited");
    f.wait_told(told + 1);
    f.wait_quiet();
    let told = f.told();
    fs::remove_dir_all(f.root().join("one")).unwrap();
    f.wait_told(told + 1);
    assert_eq!(f.list(), [named("two", "edited")]);
}

#[test]
fn a_burst_of_changes_is_told_once() {
    let f = Fixture::new();
    write(&f.root(), "one", "first");
    f.list();
    f.wait_quiet();
    for n in 0..40 {
        write(&f.root(), "one", &format!("burst {n}"));
    }
    f.wait_told(1);
    f.wait_quiet();
    assert!(f.told() <= 2, "told {} times", f.told());
}

#[test]
fn a_root_that_is_replaced_or_comes_later_is_followed() {
    let f = Fixture::new();
    write(&f.root(), "one", "first");
    f.list();
    f.wait_quiet();
    // As a branch switch does.
    fs::remove_dir_all(f.root()).unwrap();
    write(&f.root(), "one", "other branch");
    f.wait_told(1);
    f.wait_quiet();
    let told = f.told();
    write(&f.root(), "one", "edited there");
    f.wait_told(told + 1);
    f.wait_quiet();
    // `<project>/skills` did not exist at the first listing.
    let told = f.told();
    write(&f.project().join("skills"), "late", "came later");
    f.wait_told(told + 1);
}

#[test]
fn data_dir_sqlite_wal_writes_never_wake_the_skill_watcher() {
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join("data");
    let host_skills = data_dir.join("skills");
    fs::create_dir_all(&host_skills).unwrap();
    // Simulate a live GOAT data directory with SQLite store + lock files beside `<dataDir>/skills`.
    fs::write(data_dir.join("store.lock"), "").unwrap();
    fs::write(data_dir.join("threads.sqlite"), "").unwrap();
    write(&host_skills, "alpha", "initial");

    let skills = GlobalSkills::for_data_dir(&data_dir);
    let told = Arc::new(AtomicU64::new(0));
    let count = told.clone();
    skills.on_change(move || {
        count.fetch_add(1, Ordering::SeqCst);
    });
    let list = || {
        skills
            .list_unified(&SkillListOptions::default())
            .skills
            .into_iter()
            .map(|s| (s.name, s.description))
            .collect::<Vec<_>>()
    };
    assert_eq!(list(), [named("goat:alpha", "initial")]);
    // Wait until initial follow settles.
    let wait_quiet = || {
        let wakeups = || skills.catalog.kept.wakeups.load(Ordering::SeqCst);
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            let before = wakeups();
            // discipline-allow: test-fixed-sleep proving that nothing happens needs a time in which it could
            std::thread::sleep(Duration::from_millis(700));
            if wakeups() == before {
                return before;
            }
            // discipline-allow: test-wall-clock the bound of a poll
            assert!(Instant::now() < until, "the watcher never rests");
        }
    };
    let quiet = wait_quiet();
    let scans = skills.catalog.kept.scans.load(Ordering::SeqCst);

    // Hammer SQLite WAL/SHM/journal and host.json writes in `<dataDir>`.
    for i in 0..200 {
        fs::write(data_dir.join("threads.sqlite-wal"), format!("frame-{i}")).unwrap();
        fs::write(data_dir.join("threads.sqlite-shm"), format!("shm-{i}")).unwrap();
        fs::write(data_dir.join("host.json"), format!("{{\"n\":{i}}}")).unwrap();
    }
    // discipline-allow: test-fixed-sleep proving that nothing happens needs a time in which it could
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(
        skills.catalog.kept.wakeups.load(Ordering::SeqCst),
        quiet,
        "SQLite WAL/SHM churn in data_dir must cause zero skill watcher wakeups"
    );
    assert_eq!(skills.catalog.kept.scans.load(Ordering::SeqCst), scans);

    // Real edits and hyphenated skill folders (e.g. `daily-journal`) inside `<dataDir>/skills`
    // are still detected immediately via the watcher (not via polling `list()`).
    write(&host_skills, "alpha", "updated");
    write(&host_skills, "daily-journal", "journal skill");
    let until = Instant::now() + Duration::from_secs(20);
    while told.load(Ordering::SeqCst) < 1 {
        // discipline-allow: test-wall-clock the bound of a poll
        assert!(
            Instant::now() < until,
            "skill edit or daily-journal folder inside data_dir/skills was missed"
        );
        // discipline-allow: test-fixed-sleep a poll with a deadline
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        list(),
        [
            named("goat:alpha", "updated"),
            named("goat:daily-journal", "journal skill"),
        ]
    );
}

#[test]
fn missing_data_dir_skills_root_is_discovered_when_created_later() {
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join("data");
    fs::create_dir_all(&data_dir).unwrap();
    // Live data_dir without `<dataDir>/skills` yet.
    fs::write(data_dir.join("store.lock"), "").unwrap();
    fs::write(data_dir.join("threads.sqlite"), "").unwrap();

    let skills = GlobalSkills::for_data_dir(&data_dir);
    let told = Arc::new(AtomicU64::new(0));
    let count = told.clone();
    skills.on_change(move || {
        count.fetch_add(1, Ordering::SeqCst);
    });
    let list = || {
        skills
            .list_unified(&SkillListOptions::default())
            .skills
            .into_iter()
            .map(|s| (s.name, s.description))
            .collect::<Vec<_>>()
    };
    assert!(list().is_empty());

    // Wait until initial follow settles, then verify SQLite WAL/SHM churn does not wake skill-watch.
    let wait_quiet = || {
        let wakeups = || skills.catalog.kept.wakeups.load(Ordering::SeqCst);
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            let before = wakeups();
            // discipline-allow: test-fixed-sleep proving that nothing happens needs a time in which it could
            std::thread::sleep(Duration::from_millis(700));
            if wakeups() == before {
                return before;
            }
            // discipline-allow: test-wall-clock the bound of a poll
            assert!(Instant::now() < until, "the watcher never rests");
        }
    };
    let quiet = wait_quiet();
    for i in 0..50 {
        fs::write(data_dir.join("threads.sqlite-wal"), format!("frame-{i}")).unwrap();
        fs::write(data_dir.join("threads.sqlite-shm"), format!("shm-{i}")).unwrap();
    }
    // discipline-allow: test-fixed-sleep proving that nothing happens needs a time in which it could
    std::thread::sleep(Duration::from_millis(700));
    assert_eq!(skills.catalog.kept.wakeups.load(Ordering::SeqCst), quiet);

    // Creating `<dataDir>/skills/daily-journal/SKILL.md` later must still wake the watcher.
    let host_skills = data_dir.join("skills");
    write(&host_skills, "daily-journal", "created later");
    let until = Instant::now() + Duration::from_secs(20);
    while told.load(Ordering::SeqCst) < 1 {
        // discipline-allow: test-wall-clock the bound of a poll
        assert!(
            Instant::now() < until,
            "missing data_dir/skills creation was not detected"
        );
        // discipline-allow: test-fixed-sleep a poll with a deadline
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(list(), [named("goat:daily-journal", "created later")]);
}

#[test]
fn an_idle_watcher_takes_no_wakeups_and_ignores_other_files() {
    let f = Fixture::new();
    write(&f.root(), "one", "first");
    f.list();
    let quiet = f.wait_quiet();
    let scans = f.skills.catalog.kept.scans.load(Ordering::SeqCst);
    // Reading a skill, and writing files that are no skill, are no changes.
    fs::read(f.root().join("one/SKILL.md")).unwrap();
    fs::write(f.root().join("one/notes.txt"), "x").unwrap();
    fs::write(f.project().join("README.md"), "x").unwrap();
    // discipline-allow: test-fixed-sleep proving that nothing happens needs a time in which it could
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(f.skills.catalog.kept.wakeups.load(Ordering::SeqCst), quiet);
    assert_eq!(f.skills.catalog.kept.scans.load(Ordering::SeqCst), scans);
}

#[test]
fn links_out_of_the_project_are_neither_listed_nor_watched() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    let outside = f.dir.path().join("outside");
    write(&outside, "secret", "outside");
    write(&f.root(), "one", "first");
    symlink(outside.join("secret"), f.root().join("secret")).unwrap();
    symlink(&outside, f.project().join("skills")).unwrap();
    assert_eq!(f.list(), [named("one", "first")]);
    let quiet = f.wait_quiet();
    write(&outside, "secret", "changed");
    write(&outside, "another", "new");
    // discipline-allow: test-fixed-sleep proving that nothing happens needs a time in which it could
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(f.skills.catalog.kept.wakeups.load(Ordering::SeqCst), quiet);
    assert_eq!(f.told(), 0);

    // A folder that becomes a link out of the project is gone from the list.
    fs::remove_dir_all(f.root().join("one")).unwrap();
    symlink(outside.join("another"), f.root().join("one")).unwrap();
    assert!(f.list().is_empty());
}

#[test]
fn a_skill_that_is_a_link_deeper_into_its_root_is_followed() {
    let f = Fixture::new();
    write(&f.root().join(".store"), "real", "first");
    std::os::unix::fs::symlink(f.root().join(".store/real"), f.root().join("linked")).unwrap();
    assert_eq!(f.list(), [named("real", "first")]);
    f.wait_quiet();
    write(&f.root().join(".store"), "real", "edited");
    f.wait_told(1);
    assert_eq!(f.list(), [named("real", "edited")]);
}

#[test]
fn a_skill_that_comes_in_a_folder_of_folders_is_told() {
    let f = Fixture::new();
    write(&f.root().join("group"), "one", "first");
    assert_eq!(f.list(), [named("one", "first")]);
    f.wait_quiet();
    write(&f.root().join("group"), "two", "second");
    f.wait_told(1);
    f.wait_quiet();
    let told = f.told();
    write(&f.root().join("group"), "one", "edited");
    f.wait_told(told + 1);
    assert_eq!(f.list(), [named("one", "edited"), named("two", "second")]);
}

#[test]
fn the_watcher_ends_with_the_last_handle() {
    let f = Fixture::new();
    write(&f.root(), "one", "first");
    f.list();
    let weak = Arc::downgrade(&f.skills.catalog);
    let threads = Arc::downgrade(&f.skills.catalog.kept);
    let started = Instant::now();
    drop(f.skills);
    assert!(weak.upgrade().is_none());
    assert!(threads.upgrade().is_none(), "the thread still runs");
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn the_last_handle_waits_for_a_watcher_at_work() {
    let f = Fixture::new();
    write(&f.root(), "one", "first");
    f.list();
    f.wait_quiet();
    let (entered, at_work) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    let released = Mutex::new(released);
    f.skills.on_change(move || {
        let _ = entered.send(());
        let _ = released.lock().unwrap().recv();
    });
    write(&f.root(), "one", "edited");
    let bound = Duration::from_secs(20);
    at_work.recv_timeout(bound).expect("the watcher is at work");

    let catalog = Arc::downgrade(&f.skills.catalog);
    let kept = Arc::downgrade(&f.skills.catalog.kept);
    let (dropped, ended) = mpsc::channel();
    let skills = f.skills;
    let dropping = std::thread::spawn(move || {
        drop(skills);
        let _ = dropped.send(catalog.upgrade().is_none() && kept.upgrade().is_none());
    });
    let early = ended.recv_timeout(Duration::from_millis(200));
    assert_eq!(early, Err(mpsc::RecvTimeoutError::Timeout));
    drop(release);
    assert_eq!(ended.recv_timeout(bound), Ok(true));
    dropping.join().unwrap();
}

/// `cargo test -p goat2-host-skills --release catalog_bench -- --ignored --nocapture`
#[test]
#[ignore = "a measurement"]
fn catalog_bench() {
    let f = Fixture::new();
    for n in 0..150 {
        write(&f.root(), &format!("skill-{n}"), &"words ".repeat(20));
        let path = f.root().join(format!("skill-{n}/SKILL.md"));
        let mut text = fs::read_to_string(&path).unwrap();
        text.push_str(&"line of a longer skill body\n".repeat(400));
        fs::write(path, text).unwrap();
    }
    // discipline-allow: test-fixed-sleep the kernel sets a file's change time, so it has to pass
    std::thread::sleep(Duration::from_millis(2100));
    let time = |skills: &dyn Fn() -> usize| {
        let mut took: Vec<Duration> = (0..30)
            .map(|_| {
                let at = Instant::now();
                assert_eq!(skills(), 150);
                at.elapsed()
            })
            .collect();
        took.sort();
        took[took.len() / 2]
    };
    let project = f.project();
    let fresh = time(&|| {
        GlobalSkills::for_data_dir(f.dir.path())
            .list_unified(&SkillListOptions {
                cwd: Some(&project),
                ..SkillListOptions::default()
            })
            .skills
            .len()
    });
    f.list();
    let kept = time(&|| f.list().len());
    println!("150 skills: read {fresh:?}, kept {kept:?} (median of 30)");
}
