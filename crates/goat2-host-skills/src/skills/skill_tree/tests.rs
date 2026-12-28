use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU64, Ordering};

use super::*;

const SKILL: &str = "demo";
const STEPS: [Step; 9] = [
    Step::Marked,
    Step::Staged,
    Step::MovedAside,
    Step::Published,
    Step::Committed,
    Step::Restored,
    Step::Kept,
    Step::OldRemoved,
    Step::StagedRemoved,
];

struct Bench {
    _tmp: tempfile::TempDir,
    folder: PathBuf,
    dir: PathBuf,
}

fn files(guide: &'static str) -> SkillFiles {
    SkillFiles::from([
        (GUIDE, guide.into()),
        ("references/notes.md", format!("notes of {guide}").into()),
    ])
}

fn put(dir: &Path, files: &SkillFiles, observe: Observer<'_>) -> Result<(), SkillTreeError> {
    // Long, for a loaded machine.
    install(dir, files, Instant::now() + 24 * LOCK_WAIT, observe)
}

impl Bench {
    /// Nothing is installed yet.
    fn empty() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path().join("skills");
        let dir = folder.join(SKILL);
        Self {
            _tmp: tmp,
            folder,
            dir,
        }
    }

    /// Version one is installed, and a person has a file of their own in it.
    fn installed() -> Self {
        let bench = Self::empty();
        bench.put("one").unwrap();
        fs::write(bench.dir.join("mine.txt"), "mine").unwrap();
        bench
    }

    fn put(&self, guide: &'static str) -> Result<(), SkillTreeError> {
        put(&self.dir, &files(guide), &mut |_| Ok(()))
    }

    /// Installs and stops dead at `at`. False when the install never came to that step.
    fn crash(&self, guide: &'static str, at: Step) -> bool {
        self.crash_after(guide, at, &mut || {})
    }

    fn crash_after(&self, guide: &'static str, at: Step, before: &mut dyn FnMut()) -> bool {
        let files = files(guide);
        catch_unwind(AssertUnwindSafe(|| {
            let _ = put(&self.dir, &files, &mut |step| {
                if step == at {
                    before();
                    std::panic::panic_any("crash");
                }
                Ok(())
            });
        }))
        .is_err()
    }

    fn text(&self, rel: &str) -> String {
        fs::read_to_string(below(&self.dir, rel)).unwrap()
    }

    fn holds(&self, guide: &str) {
        assert_eq!(self.text(GUIDE), guide);
        assert_eq!(
            self.text("references/notes.md"),
            format!("notes of {guide}")
        );
    }

    /// The names beside the skill, without the lock and the state.
    fn beside(&self) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(&self.folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| ![SKILL, LOCK_FILE, STATE_FILE].contains(&name.as_str()))
            .collect();
        names.sort();
        names
    }

    fn settled(&self) {
        assert_eq!(self.beside(), Vec::<String>::new());
        assert_eq!(read_state(&self.folder).unwrap().replacing, BTreeMap::new());
    }

    fn state(&self) -> State {
        read_state(&self.folder).unwrap()
    }
}

#[test]
fn a_new_version_replaces_the_old_one_and_keeps_what_a_person_added() {
    let bench = Bench::installed();
    fs::create_dir_all(bench.dir.join("extra/deep")).unwrap();
    fs::write(bench.dir.join("extra/deep/a"), "a").unwrap();
    bench.put("two").unwrap();
    bench.holds("two");
    assert_eq!(bench.text("mine.txt"), "mine");
    assert_eq!(bench.text("extra/deep/a"), "a");
    bench.settled();
    assert_eq!(bench.state().backups, []);
}

#[test]
fn the_same_version_writes_nothing() {
    let bench = Bench::installed();
    let mut steps = Vec::new();
    fs::remove_file(bench.folder.join(LOCK_FILE)).unwrap();
    put(&bench.dir, &files("one"), &mut |step| {
        steps.push(step);
        Ok(())
    })
    .unwrap();
    assert_eq!(steps, []);
    assert!(!bench.folder.join(LOCK_FILE).exists(), "no lock was needed");
}

#[test]
fn files_that_are_right_already_are_only_recorded() {
    let bench = Bench::installed();
    fs::remove_file(bench.folder.join(STATE_FILE)).unwrap();
    put(&bench.dir, &files("one"), &mut |step| panic!("{step:?}")).unwrap();
    assert_eq!(bench.state().installed[SKILL].len(), 2);
}

#[test]
fn a_file_that_a_new_version_dropped_goes_unless_a_person_changed_it() {
    let bench = Bench::installed();
    let only_guide = SkillFiles::from([(GUIDE, "one".into())]);
    put(&bench.dir, &only_guide, &mut |_| Ok(())).unwrap();
    assert!(!bench.dir.join("references/notes.md").exists());

    bench.put("one").unwrap();
    fs::write(bench.dir.join("references/notes.md"), "changed").unwrap();
    put(&bench.dir, &only_guide, &mut |_| Ok(())).unwrap();
    assert_eq!(bench.text("references/notes.md"), "changed");
}

/// Wherever an upgrade dies, the next install settles it: first to one complete version, then to the new one.
#[test]
fn a_crash_at_any_step_of_an_upgrade_is_recovered() {
    let mut reached = 0;
    for at in STEPS {
        let bench = Bench::installed();
        if !bench.crash("two", at) {
            continue;
        }
        reached += 1;
        recover(&bench.folder, &mut |_| Ok(())).unwrap();
        bench.settled();
        let whole = bench.text(GUIDE);
        let expected = match at {
            Step::Marked | Step::Staged | Step::MovedAside => "one",
            _ => "two",
        };
        assert_eq!(whole, expected, "{at:?}");
        bench.holds(expected);
        assert_eq!(bench.text("mine.txt"), "mine", "{at:?}");

        bench.put("two").unwrap();
        bench.holds("two");
        bench.settled();
        assert_eq!(bench.state().backups, [], "{at:?}");
    }
    assert_eq!(reached, 6);
}

#[test]
fn a_crash_at_any_step_of_a_first_install_is_recovered() {
    for (at, landed) in [
        (Step::Marked, false),
        (Step::Staged, false),
        (Step::Published, true),
    ] {
        let bench = Bench::empty();
        assert!(bench.crash("one", at));
        recover(&bench.folder, &mut |_| Ok(())).unwrap();
        bench.settled();
        assert_eq!(bench.dir.exists(), landed, "{at:?}");
        assert_eq!(bench.state().installed.contains_key(SKILL), landed);
        bench.put("one").unwrap();
        bench.holds("one");
    }
}

/// Recovery itself may die at any step, any number of times.
#[test]
fn a_crash_in_the_recovery_is_recovered() {
    for at in STEPS {
        for again in STEPS {
            let bench = Bench::installed();
            if !bench.crash("two", at) {
                continue;
            }
            let _ = catch_unwind(AssertUnwindSafe(|| {
                recover(&bench.folder, &mut |step| {
                    if step == again {
                        std::panic::panic_any("crash");
                    }
                    Ok(())
                })
            }));
            recover(&bench.folder, &mut |_| Ok(())).unwrap();
            bench.settled();
            let whole = bench.text(GUIDE);
            assert!(whole == "one" || whole == "two", "{at:?} {again:?}");
            bench.holds(&whole);
            assert_eq!(bench.text("mine.txt"), "mine", "{at:?} {again:?}");
        }
    }
}

#[test]
fn a_half_deleted_old_folder_never_comes_back() {
    let bench = Bench::installed();
    assert!(bench.crash("two", Step::Committed));
    let previous = bench.folder.join(&bench.state().replacing[SKILL].previous);
    fs::remove_file(previous.join(GUIDE)).unwrap();
    fs::remove_dir_all(&bench.dir).unwrap();
    recover(&bench.folder, &mut |_| Ok(())).unwrap();
    bench.settled();
    assert!(!bench.dir.exists());
}

#[test]
fn an_edit_made_during_the_swap_stops_it_and_stays() {
    let changes: [fn(&Path); 3] = [
        |dir| fs::write(dir.join(GUIDE), "my edit").unwrap(),
        |dir| fs::write(dir.join("mine.txt"), "more").unwrap(),
        |dir| fs::write(dir.join("new.txt"), "new").unwrap(),
    ];
    for change in changes {
        let bench = Bench::installed();
        let mut after = None;
        let result = put(&bench.dir, &files("two"), &mut |step| {
            if step == Step::Staged {
                change(&bench.dir);
                after = scan(&bench.dir).unwrap();
            }
            Ok(())
        });
        assert!(matches!(result, Err(SkillTreeError::Changed)), "{result:?}");
        assert_eq!(scan(&bench.dir).unwrap(), after);
        bench.settled();
    }
}

#[test]
fn an_edit_then_a_crash_keeps_the_edit() {
    let bench = Bench::installed();
    let guide = bench.dir.join(GUIDE);
    let old = bench.folder.clone();
    assert!(bench.crash_after("two", Step::MovedAside, &mut || {
        let previous = read_state(&old).unwrap().replacing[SKILL].previous.clone();
        fs::write(old.join(previous).join(GUIDE), "my edit").unwrap();
    }));
    assert!(!guide.exists());
    recover(&bench.folder, &mut |_| Ok(())).unwrap();
    assert_eq!(bench.text(GUIDE), "my edit");
    bench.settled();
}

/// A person puts a folder in the gap between the two renames, and the host may die at any later step.
#[test]
fn a_folder_made_in_the_gap_is_kept_and_so_is_the_old_one() {
    for at in [None, Some(Step::Kept), Some(Step::StagedRemoved)] {
        let bench = Bench::installed();
        let files = files("two");
        let result = catch_unwind(AssertUnwindSafe(|| {
            put(&bench.dir, &files, &mut |step| {
                if step == Step::MovedAside {
                    fs::create_dir(&bench.dir).unwrap();
                    fs::write(bench.dir.join(GUIDE), "theirs").unwrap();
                }
                if Some(step) == at {
                    std::panic::panic_any("crash");
                }
                Ok(())
            })
        }));
        assert_eq!(result.is_err(), at.is_some());
        recover(&bench.folder, &mut |_| Ok(())).unwrap();
        assert_eq!(bench.text(GUIDE), "theirs", "{at:?}");
        let kept = bench.beside();
        assert_eq!(kept.len(), 1, "{at:?} {kept:?}");
        assert!(kept[0].starts_with(".demo.goat-kept-"), "{kept:?}");
        let old = bench.folder.join(&kept[0]);
        assert_eq!(fs::read_to_string(old.join("mine.txt")).unwrap(), "mine");
        assert_eq!(bench.state().replacing, BTreeMap::new());
    }
}

#[test]
fn an_old_folder_edited_after_the_swap_is_kept() {
    let bench = Bench::installed();
    assert!(bench.crash("two", Step::Published));
    let previous = bench.folder.join(&bench.state().replacing[SKILL].previous);
    fs::write(previous.join("late.txt"), "late").unwrap();
    recover(&bench.folder, &mut |_| Ok(())).unwrap();
    bench.holds("two");
    let kept = bench.beside();
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert!(bench.folder.join(&kept[0]).join("late.txt").exists());
}

#[test]
fn an_io_error_before_the_new_folder_is_in_place_restores_the_old_one() {
    for at in [Step::Marked, Step::Staged, Step::MovedAside] {
        let bench = Bench::installed();
        let before = scan(&bench.dir).unwrap();
        let result = put(&bench.dir, &files("two"), &mut |step| {
            if step == at {
                return Err(io::Error::other("disk full"));
            }
            Ok(())
        });
        assert!(matches!(result, Err(SkillTreeError::Io(_))), "{at:?}");
        assert_eq!(scan(&bench.dir).unwrap(), before, "{at:?}");
        bench.settled();
    }
}

#[test]
fn a_failed_cleanup_is_no_failed_install_and_is_done_later() {
    let bench = Bench::installed();
    put(&bench.dir, &files("two"), &mut |step| match step {
        Step::Committed => Err(io::Error::other("in use")),
        _ => Ok(()),
    })
    .unwrap();
    bench.holds("two");
    assert!(bench.state().replacing[SKILL].committed);
    bench.put("two").unwrap();
    bench.settled();
}

#[test]
fn a_held_lock_leaves_the_old_guide_in_use() {
    let bench = Bench::installed();
    let held = lock(&bench.folder, Instant::now()).unwrap();
    let hurried = Installer {
        deadline: Instant::now(),
    };
    let result = install(&bench.dir, &files("two"), hurried.deadline, &mut |_| Ok(()));
    assert!(matches!(result, Err(SkillTreeError::Locked)), "{result:?}");
    assert_eq!(
        hurried.install(&bench.dir, &files("two")),
        Some(bench.dir.join(GUIDE))
    );
    bench.holds("one");
    assert_eq!(
        hurried.install(&bench.folder.join("other"), &files("x")),
        None
    );
    drop(held);
    bench.put("two").unwrap();
    bench.holds("two");
}

#[test]
fn installs_at_the_same_time_leave_one_whole_version() {
    let bench = Bench::installed();
    let failed = AtomicU64::new(0);
    std::thread::scope(|scope| {
        for guide in ["two", "three", "two", "three"] {
            let (bench, failed) = (&bench, &failed);
            scope.spawn(move || {
                for _ in 0..5 {
                    if bench.put(guide).is_err() {
                        failed.fetch_add(1, Ordering::Relaxed);
                    }
                }
            });
        }
    });
    assert_eq!(failed.into_inner(), 0);
    let whole = bench.text(GUIDE);
    bench.holds(&whole);
    assert_eq!(bench.text("mine.txt"), "mine");
    bench.settled();
    assert_eq!(bench.state().backups, []);
}

#[test]
fn an_edited_guide_is_backed_up_once_and_a_lost_record_is_forgotten() {
    let bench = Bench::installed();
    for _ in 0..2 {
        fs::write(bench.dir.join(GUIDE), "my edit").unwrap();
        bench.put("one").unwrap();
    }
    let backups = bench.state().backups;
    assert_eq!(backups.len(), 1);
    let path = bench.folder.join(&backups[0].file);
    assert_eq!(fs::read_to_string(&path).unwrap(), "my edit");

    fs::write(&path, "a person's now").unwrap();
    bench.put("two").unwrap();
    assert_eq!(bench.state().backups, []);
    assert_eq!(fs::read_to_string(&path).unwrap(), "a person's now");
}

/// The one backup of `bench`, which has `text`.
fn backed_up(bench: &Bench, text: &str) {
    let backups = bench.state().backups;
    assert_eq!(backups.len(), 1, "{backups:?}");
    let path = bench.folder.join(&backups[0].file);
    assert_eq!(fs::read_to_string(path).unwrap(), text);
}

#[test]
fn a_persons_file_at_a_path_that_a_new_version_ships_is_backed_up() {
    let bench = Bench::empty();
    let only_guide = SkillFiles::from([(GUIDE, "one".into())]);
    put(&bench.dir, &only_guide, &mut |_| Ok(())).unwrap();
    fs::create_dir(bench.dir.join("references")).unwrap();
    fs::write(bench.dir.join("references/notes.md"), "my notes").unwrap();
    bench.put("two").unwrap();
    bench.holds("two");
    backed_up(&bench, "my notes");
}

#[test]
fn a_changed_file_that_was_dropped_and_ships_again_is_backed_up() {
    let bench = Bench::installed();
    fs::write(bench.dir.join("references/notes.md"), "changed").unwrap();
    let only_guide = SkillFiles::from([(GUIDE, "two".into())]);
    put(&bench.dir, &only_guide, &mut |_| Ok(())).unwrap();
    assert_eq!(bench.state().backups, []);
    bench.put("three").unwrap();
    bench.holds("three");
    backed_up(&bench, "changed");
}

#[test]
fn without_a_record_of_what_goat_installed_a_replaced_file_is_backed_up() {
    let bench = Bench::installed();
    fs::write(bench.dir.join(GUIDE), "my edit").unwrap();
    fs::remove_file(bench.folder.join(STATE_FILE)).unwrap();
    let new_guide = SkillFiles::from([
        (GUIDE, "two".into()),
        ("references/notes.md", "notes of one".into()),
    ]);
    put(&bench.dir, &new_guide, &mut |_| Ok(())).unwrap();
    backed_up(&bench, "my edit");
}

#[test]
fn a_state_with_foreign_paths_moves_and_deletes_nothing() {
    let bench = Bench::installed();
    let precious = bench.folder.join("precious");
    fs::create_dir(&precious).unwrap();
    fs::write(precious.join("a"), "a").unwrap();
    edit_state(&bench.folder, |state| {
        for (skill, staged, previous) in [
            (SKILL, "precious", ".demo.goat-previous-0011223344556677"),
            ("gone", ".gone.goat-staged-0011223344556677", "precious"),
            ("../up", "../precious", "precious"),
        ] {
            state.replacing.insert(
                skill.into(),
                Replacing {
                    staged: staged.into(),
                    previous: previous.into(),
                    committed: true,
                    ..Default::default()
                },
            );
        }
    })
    .unwrap();
    recover(&bench.folder, &mut |step| panic!("{step:?}")).unwrap();
    assert_eq!(bench.state().replacing, BTreeMap::new());
    assert_eq!(fs::read_to_string(precious.join("a")).unwrap(), "a");
    bench.holds("one");
}

#[test]
fn an_unreadable_state_is_moved_aside_and_the_old_folder_comes_back() {
    let bench = Bench::installed();
    assert!(bench.crash("two", Step::MovedAside));
    fs::write(bench.folder.join(STATE_FILE), "{ torn").unwrap();
    recover(&bench.folder, &mut |_| Ok(())).unwrap();
    bench.holds("one");
    let aside = bench.folder.join(format!("{STATE_FILE}.unreadable"));
    assert_eq!(fs::read_to_string(aside).unwrap(), "{ torn");
    bench.put("two").unwrap();
    bench.holds("two");
}

/// The state goes last: while it is unreadable, the next install tries again.
#[test]
fn the_old_folder_comes_back_before_an_unreadable_state_is_moved() {
    let bench = Bench::installed();
    assert!(bench.crash("two", Step::MovedAside));
    fs::write(bench.folder.join(STATE_FILE), "{ torn").unwrap();
    let in_the_way = bench.folder.join(format!("{STATE_FILE}.unreadable"));
    fs::create_dir(&in_the_way).unwrap();
    fs::write(in_the_way.join("a"), "a").unwrap();
    assert!(recover(&bench.folder, &mut |_| Ok(())).is_err());
    bench.holds("one");
    assert!(bench.folder.join(STATE_FILE).exists());
}

#[cfg(unix)]
mod unix {
    use std::os::unix::fs::{PermissionsExt, symlink};

    use super::*;

    fn mode(path: &Path) -> u32 {
        fs::symlink_metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn new_and_temporary_files_are_private_and_old_ones_keep_their_mode() {
        let bench = Bench::empty();
        put(&bench.dir, &files("one"), &mut |step| {
            if step == Step::Staged {
                let staged = bench.folder.join(&bench.state().replacing[SKILL].staged);
                assert_eq!(mode(&staged), 0o700);
                assert_eq!(mode(&staged.join("references")), 0o700);
                assert_eq!(mode(&staged.join(GUIDE)), 0o600);
            }
            Ok(())
        })
        .unwrap();
        for file in [LOCK_FILE, STATE_FILE] {
            assert_eq!(mode(&bench.folder.join(file)), 0o600, "{file}");
        }
        assert_eq!(mode(&bench.dir.join(GUIDE)), 0o600);

        let script = bench.dir.join("run.sh");
        fs::write(&script, "#!/bin/sh").unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        fs::set_permissions(bench.dir.join(GUIDE), fs::Permissions::from_mode(0o644)).unwrap();
        let locked = bench.dir.join("locked");
        fs::create_dir(&locked).unwrap();
        fs::write(locked.join("a"), "a").unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
        bench.put("two").unwrap();
        assert_eq!(mode(&script), 0o755);
        assert_eq!(mode(&bench.dir.join(GUIDE)), 0o644);
        assert_eq!(mode(&locked), 0o555);
        bench.settled();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn links_move_along_as_links_and_what_they_lead_to_stays() {
        let bench = Bench::installed();
        let outside = bench.folder.with_file_name("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("a"), "a").unwrap();
        symlink(&outside, bench.dir.join("linked")).unwrap();
        bench.put("two").unwrap();
        assert_eq!(fs::read_link(bench.dir.join("linked")).unwrap(), outside);
        assert_eq!(fs::read_to_string(outside.join("a")).unwrap(), "a");
    }

    #[test]
    fn a_link_in_place_of_the_old_folder_is_not_restored() {
        let bench = Bench::installed();
        assert!(bench.crash("two", Step::MovedAside));
        let previous = bench.folder.join(&bench.state().replacing[SKILL].previous);
        let outside = bench.folder.with_file_name("outside");
        fs::rename(&previous, &outside).unwrap();
        symlink(&outside, &previous).unwrap();
        recover(&bench.folder, &mut |_| Ok(())).unwrap();
        assert!(!bench.dir.exists());
        assert_eq!(fs::read_link(&previous).unwrap(), outside);
        assert!(outside.join(GUIDE).exists());
    }

    #[test]
    fn a_link_at_the_backup_name_stops_the_swap() {
        let bench = Bench::installed();
        fs::write(bench.dir.join(GUIDE), "my edit").unwrap();
        bench.put("one").unwrap();
        let backup = bench.folder.join(&bench.state().backups[0].file);
        let elsewhere = bench.folder.with_file_name("elsewhere");
        fs::rename(&backup, &elsewhere).unwrap();
        symlink(&elsewhere, &backup).unwrap();

        fs::write(bench.dir.join(GUIDE), "my edit").unwrap();
        assert!(bench.put("two").is_err());
        assert_eq!(bench.text(GUIDE), "my edit");
        assert_eq!(fs::read_link(&backup).unwrap(), elsewhere);
    }
}
