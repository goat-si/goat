//! The rules and the file work of the build-output cleanup, on real folders without a host. What the
//! host adds (threads, leases, settings) is in [super::host_tests].

use std::cell::Cell;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use goat2_host_core::diagnostics::reclaim::{Holder, holders};

use super::plan::{Item, MIN_IDLE, MIN_IDLE_RELEASE, MIN_IDLE_UNSEEN, Planner, Policy, Why};
use super::producers::{ASIDE_PREFIX, Output, Tool, find, newest_change};
use super::remove::{Kept, Removal, Removed, survey};

pub(super) const TAG: &str = "Signature: 8a477f597d28d172789f06886806bc55\n# made by cargo\n";
pub(super) const MIB: usize = 1024 * 1024;
const GB: u64 = 1_000_000_000;

pub(super) fn put(path: &Path, bytes: usize) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let file = fs::File::create(path).unwrap();
    std::io::Write::write_all(&mut &file, &vec![7u8; bytes]).unwrap();
    // Blocks are counted: they must be on the disk.
    file.sync_all().unwrap();
}

pub(super) struct Tree {
    pub(super) _dir: tempfile::TempDir,
    pub(super) root: PathBuf,
}

/// A worktree with source and what a debug and a release build leave.
fn tree() -> Tree {
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap().join("작업 폴더");
    put(&root.join("Cargo.toml"), 10);
    put(&root.join("src/main.rs"), 10);
    let target = root.join("target");
    fs::create_dir_all(&target).unwrap();
    fs::write(target.join("CACHEDIR.TAG"), TAG).unwrap();
    for profile in ["debug", "release"] {
        put(&target.join(profile).join(".cargo-lock"), 0);
        put(&target.join(profile).join("deps/app-1"), 2 * MIB);
        put(&target.join(profile).join(".fingerprint/app-1/dep"), 100);
        put(&target.join(profile).join("build/app-1/out/gen.rs"), 100);
        fs::hard_link(
            target.join(profile).join("deps/app-1"),
            target.join(profile).join("app"),
        )
        .unwrap();
    }
    put(&target.join("notes.txt"), 20);
    put(&target.join("debug/mine.txt"), 20);
    Tree { _dir: dir, root }
}

pub(super) fn manifests(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

/// The debug outputs of the project; its release has a rule of its own (layout_tests).
fn debug_of(root: &Path) -> Vec<Output> {
    let mut found = find(root, &manifests(&["Cargo.toml"]));
    found.retain(|output| output.tool != Tool::CargoRelease);
    found
}

fn only(root: &Path) -> Output {
    let mut found = debug_of(root);
    assert_eq!(found.len(), 1, "{found:?}");
    found.remove(0)
}

fn nobody() -> Option<Vec<Holder>> {
    Some(Vec::new())
}

pub(super) fn remove_with(
    root: &Path,
    output: &Output,
    holders: &dyn Fn() -> Option<Vec<Holder>>,
    stop: &dyn Fn() -> bool,
) -> Result<u64, Kept> {
    Removal {
        worktree: root,
        output,
        planned: newest_change(output).unwrap(),
        at_least: MIB as u64,
        holders,
        stop,
    }
    .run(|| {})
    .map(|removed| {
        assert_eq!(removed.rest, None);
        removed.freed
    })
}

/// Everything that goes, in order, when every removal works.
fn choose(items: &[Item], policy: &Policy) -> Vec<(usize, Why)> {
    let mut planner = Planner::new(items.iter().copied().map(Some).collect(), *policy);
    std::iter::from_fn(|| planner.next()).collect()
}

pub(super) fn remove(root: &Path, output: &Output) -> Result<u64, Kept> {
    remove_with(root, output, &nobody, &|| false)
}

pub(super) fn asides(output: &Output) -> usize {
    fs::read_dir(&output.folder)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(ASIDE_PREFIX))
        .count()
}

/// A child that still has a copy of the descriptor (between its start and its own program) does not
/// keep the lock once the removal is over.
#[cfg(unix)]
#[test]
fn locks_end_with_the_removal_whoever_has_a_copy() {
    let t = tree();
    let output = only(&t.root);
    let copies = std::cell::RefCell::new(Vec::new());
    let copy_all = || {
        // Every descriptor of this process on the lock file, as a fork would copy it.
        let lock = output.folder.join(".cargo-lock");
        for fd in 3..1024 {
            // SAFETY: only valid descriptors are copied, and each copy is owned here.
            let copy = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 1024) };
            if copy < 0 {
                continue;
            }
            let copy =
                unsafe { <std::os::fd::OwnedFd as std::os::fd::FromRawFd>::from_raw_fd(copy) };
            let same = {
                use std::os::unix::fs::MetadataExt;
                let (a, b) = (
                    fs::File::from(copy.try_clone().unwrap())
                        .metadata()
                        .unwrap(),
                    fs::metadata(&lock).unwrap(),
                );
                (a.dev(), a.ino()) == (b.dev(), b.ino())
            };
            if same {
                copies.borrow_mut().push(copy);
            }
        }
        None
    };
    assert_eq!(
        remove_with(&t.root, &output, &copy_all, &|| false),
        Err(Kept::UseUnknown)
    );
    assert_eq!(copies.borrow().len(), 1);
    remove(&t.root, &output).unwrap();
}

/// Everything a build made in the debug profile is still under its name.
fn untouched(root: &Path) {
    for path in [
        "deps/app-1",
        ".fingerprint/app-1/dep",
        "build/app-1/out/gen.rs",
        "app",
    ] {
        assert!(root.join("target/debug").join(path).exists(), "{path}");
    }
}

#[test]
fn only_the_debug_parts_go_and_the_bytes_are_exact() {
    let t = tree();
    let output = only(&t.root);
    assert_eq!(output.tool, Tool::Cargo);
    assert_eq!(output.parts, [".fingerprint", "deps", "build"]);
    let freed = remove(&t.root, &output).unwrap();
    // The program and its second name in the profile folder are one file.
    let two = 2 * MIB as u64;
    assert!((two..two + MIB as u64 / 2).contains(&freed), "{freed}");
    let debug = t.root.join("target/debug");
    for gone in ["deps", ".fingerprint", "build", "app"] {
        assert!(!debug.join(gone).exists(), "{gone}");
    }
    assert_eq!(asides(&output), 0);
    for stays in [
        "src/main.rs",
        "Cargo.toml",
        "target/CACHEDIR.TAG",
        "target/notes.txt",
        "target/debug/mine.txt",
        "target/debug/.cargo-lock",
        "target/release/deps/app-1",
        "target/release/app",
        "target/release/.fingerprint/app-1/dep",
    ] {
        assert!(t.root.join(stays).exists(), "{stays}");
    }
    // Nothing is left to find, so a second pass frees nothing.
    assert!(debug_of(&t.root).is_empty());
}

#[test]
fn a_folder_no_tool_marked_is_never_found() {
    let t = tree();
    let tag = t.root.join("target/CACHEDIR.TAG");
    assert!(find(&t.root, &[]).is_empty(), "no tracked manifest");
    fs::write(&tag, "Signature: something else").unwrap();
    assert!(find(&t.root, &manifests(&["Cargo.toml"])).is_empty());
    fs::remove_file(&tag).unwrap();
    assert!(find(&t.root, &manifests(&["Cargo.toml"])).is_empty());
    fs::write(&tag, TAG).unwrap();
    fs::remove_file(t.root.join("target/debug/.cargo-lock")).unwrap();
    assert!(debug_of(&t.root).is_empty());
}

#[cfg(unix)]
#[test]
fn links_and_ways_out_of_the_worktree_are_refused() {
    use std::os::unix::fs::symlink;
    let t = tree();
    let outside = t.root.parent().unwrap().join("outside");
    fs::rename(t.root.join("target"), &outside).unwrap();
    symlink(&outside, t.root.join("target")).unwrap();
    assert!(find(&t.root, &manifests(&["Cargo.toml"])).is_empty());
    // A linked parent of the output, and a name that climbs out.
    symlink(t.root.parent().unwrap(), t.root.join("up")).unwrap();
    fs::rename(&outside, t.root.parent().unwrap().join("target")).unwrap();
    assert!(find(&t.root, &manifests(&["up/Cargo.toml", "../Cargo.toml"])).is_empty());
    // A linked part is no part; what it points to stays.
    let t = tree();
    let kept = t.root.parent().unwrap().join("kept");
    fs::rename(t.root.join("target/debug/deps"), &kept).unwrap();
    symlink(&kept, t.root.join("target/debug/deps")).unwrap();
    let output = only(&t.root);
    assert_eq!(output.parts, [".fingerprint", "build"]);
    // A link inside a part is removed as a link.
    symlink(&kept, t.root.join("target/debug/build/away")).unwrap();
    put(&t.root.join("target/debug/build/big"), 2 * MIB);
    remove(&t.root, &output).unwrap();
    assert!(kept.join("app-1").exists());
}

#[cfg(unix)]
#[test]
fn a_running_build_keeps_everything() {
    use std::os::fd::AsRawFd;
    let t = tree();
    let output = only(&t.root);
    for name in super::producers::CARGO_LOCKS {
        let path = output.folder.join(name);
        let lock = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .unwrap();
        // Cargo holds some of its locks shared.
        // SAFETY: the descriptor is open for the whole call.
        assert_eq!(unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_SH) }, 0);
        assert_eq!(remove(&t.root, &output), Err(Kept::Building), "{name}");
        untouched(&t.root);
    }
    // A lock file that is a link is not followed.
    let lock = output.folder.join(".cargo-build-lock");
    fs::remove_file(&lock).unwrap();
    std::os::unix::fs::symlink(t.root.join("src/main.rs"), &lock).unwrap();
    assert_eq!(remove(&t.root, &output), Err(Kept::Building));
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn a_program_anywhere_in_the_worktree_keeps_it_and_our_own_locks_do_not() {
    let t = tree();
    let output = only(&t.root);
    // Another process that only works in the source folder, its path not ASCII.
    let mut other = std::process::Command::new("sleep")
        .arg("600")
        .current_dir(t.root.join("src"))
        .spawn()
        .unwrap();
    // Its working folder is set before it runs, so it is there as soon as the spawn returned.
    let kept = remove_with(&t.root, &output, &holders, &|| false);
    other.kill().unwrap();
    other.wait().unwrap();
    assert_eq!(kept, Err(Kept::InUse));
    untouched(&t.root);
    // This process with a file open there, other than the locks it takes.
    let open = fs::File::open(t.root.join("Cargo.toml")).unwrap();
    let kept = remove_with(&t.root, &output, &holders, &|| false);
    assert_eq!(kept, Err(Kept::InUse));
    drop(open);
    // The locks the removal holds do not stop it.
    remove_with(&t.root, &output, &holders, &|| false).unwrap();
    assert!(!output.folder.join("deps").exists());
}

#[test]
fn unknown_use_a_mount_and_a_late_program_keep_it() {
    let t = tree();
    let output = only(&t.root);
    let unknown = remove_with(&t.root, &output, &|| None, &|| false);
    assert_eq!(unknown, Err(Kept::UseUnknown));
    let mount = output.folder.join("deps/mounted");
    let mounted = || {
        Some(vec![Holder {
            pid: None,
            path: mount.clone(),
        }])
    };
    let kept = remove_with(&t.root, &output, &mounted, &|| false);
    assert_eq!(kept, Err(Kept::InUse));
    // A program that starts after the first look: the parts go back.
    let looks = Cell::new(0);
    let late = || {
        looks.set(looks.get() + 1);
        let found = (looks.get() > 1).then(|| Holder {
            pid: Some(1),
            path: t.root.join("target/debug/mine.txt"),
        });
        Some(found.into_iter().collect())
    };
    let kept = remove_with(&t.root, &output, &late, &|| false);
    assert_eq!((kept, looks.get()), (Err(Kept::InUse), 2));
    untouched(&t.root);
    assert_eq!(asides(&output), 0);
}

#[test]
fn what_a_build_may_not_have_made_stays() {
    for name in ["user.db", "Data.SQLite3", "store.mdb", "x.sqlite-wal"] {
        let t = tree();
        put(&t.root.join("target/debug/deps").join(name), 10);
        let output = only(&t.root);
        // The rest is too small to be worth a rebuild.
        assert_eq!(remove(&t.root, &output), Err(Kept::Small), "{name}");
        untouched(&t.root);
    }
    // A repository in one part keeps that part; the others still go.
    let t = tree();
    put(
        &t.root.join("target/debug/build/app-1/out/clone/.git/HEAD"),
        10,
    );
    let output = only(&t.root);
    remove(&t.root, &output).unwrap();
    assert!(
        output
            .folder
            .join("build/app-1/out/clone/.git/HEAD")
            .exists()
    );
    assert!(!output.folder.join("deps").exists());
    // Fingerprints that cannot go keep everything: Cargo would trust output that is gone.
    let t = tree();
    put(&t.root.join("target/debug/.fingerprint/odd.db"), 10);
    let output = only(&t.root);
    assert_eq!(
        remove(&t.root, &output),
        Err(Kept::Holds("a database file"))
    );
    untouched(&t.root);
}

#[test]
fn a_build_since_the_plan_keeps_it() {
    let t = tree();
    let output = only(&t.root);
    let planned = newest_change(&output).unwrap();
    let later = planned + Duration::from_secs(5);
    let file = fs::File::options()
        .write(true)
        .open(output.folder.join("deps/app-1"))
        .unwrap();
    file.set_modified(later).unwrap();
    assert_eq!(newest_change(&output), Some(later));
    let kept = Removal {
        worktree: &t.root,
        output: &output,
        planned,
        at_least: 0,
        holders: &nobody,
        stop: &|| false,
    }
    .run(|| {});
    assert_eq!(kept, Err(Kept::Changed));
    untouched(&t.root);
}

#[test]
fn a_stop_half_way_says_what_it_freed_and_the_rest_is_due_at_once() {
    let t = tree();
    put(&t.root.join("target/debug/.fingerprint/app-1/big"), 2 * MIB);
    let output = only(&t.root);
    let planned = newest_change(&output).unwrap();
    // Stops once the first part (the fingerprints) is gone.
    let asked = Cell::new(0);
    let moved = Cell::new(false);
    let removed = Removal {
        worktree: &t.root,
        output: &output,
        planned,
        at_least: MIB as u64,
        holders: &nobody,
        stop: &|| {
            asked.set(asked.get() + 1);
            asked.get() > 2
        },
    }
    .run(|| {
        // The lease ends here: nothing has its name any more, and a build may start.
        assert!(!output.folder.join("deps").exists());
        assert!(!output.folder.join(".fingerprint").exists());
        assert_eq!(asides(&output), 3);
        moved.set(true);
    });
    let Ok(Removed { freed, rest }) = removed else {
        panic!("{removed:?}");
    };
    let two = 2 * MIB as u64;
    assert!((two..two + MIB as u64 / 2).contains(&freed), "{freed}");
    assert_eq!((rest, moved.get()), (Some(Kept::Stopped), true));
    assert_eq!(asides(&output), 2);
    // What is left does not look new, so the next pass takes it.
    let output = only(&t.root);
    assert_eq!((output.parts.len(), output.leftovers.len()), (0, 2));
    assert!(newest_change(&output).unwrap() <= planned);
    remove(&t.root, &output).unwrap();
    assert_eq!(asides(&output), 0);
    assert!(t.root.join("target/debug/mine.txt").exists());
    assert!(debug_of(&t.root).is_empty());
}

#[test]
fn parts_that_went_back_do_not_look_new() {
    let t = tree();
    let output = only(&t.root);
    let planned = newest_change(&output).unwrap();
    let looks = Cell::new(0);
    let late = || {
        looks.set(looks.get() + 1);
        let found = (looks.get() > 1).then(|| Holder {
            pid: Some(1),
            path: t.root.join("src/main.rs"),
        });
        Some(found.into_iter().collect())
    };
    let kept = remove_with(&t.root, &output, &late, &|| false);
    assert_eq!(kept, Err(Kept::InUse));
    assert_eq!(newest_change(&output), Some(planned));
}

#[cfg(unix)]
#[test]
fn a_target_swapped_for_a_link_after_the_plan_is_not_touched() {
    let t = tree();
    let output = only(&t.root);
    let outside = t.root.parent().unwrap().join("outside");
    fs::rename(t.root.join("target"), &outside).unwrap();
    std::os::unix::fs::symlink(&outside, t.root.join("target")).unwrap();
    assert_eq!(remove(&t.root, &output), Err(Kept::Changed));
    assert!(outside.join("debug/deps/app-1").exists());
    assert_eq!(asides(&output), 0);
}

#[cfg(unix)]
#[test]
fn a_file_the_compiler_cache_also_has_frees_nothing() {
    let t = tree();
    let cache = t.root.parent().unwrap().join("cache");
    fs::create_dir_all(&cache).unwrap();
    let program = t.root.join("target/debug/deps/app-1");
    fs::hard_link(&program, cache.join("blob")).unwrap();
    let output = only(&t.root);
    assert_eq!(remove(&t.root, &output), Err(Kept::Small));
    // One that is ours alone frees its bytes; the shared one still counts nothing.
    put(&t.root.join("target/debug/deps/own"), 3 * MIB);
    let freed = remove(&t.root, &output).unwrap();
    let three = 3 * MIB as u64;
    assert!((three..three + MIB as u64 / 2).contains(&freed), "{freed}");
    assert!(cache.join("blob").exists());
}

#[test]
fn swift_debug_output_needs_its_state_file() {
    let t = tree();
    let build = t.root.join("ios/.build");
    put(&t.root.join("ios/Package.swift"), 10);
    put(&build.join("arm64-apple-macosx/debug/App.o"), 2 * MIB);
    put(&build.join("arm64-apple-macosx/release/App"), 10);
    put(&build.join("checkouts/lib/file"), 10);
    let names = manifests(&["ios/Package.swift"]);
    assert!(find(&t.root, &names).is_empty());
    put(&build.join("workspace-state.json"), 2);
    let found = find(&t.root, &names);
    assert_eq!(found.len(), 1);
    assert_eq!(
        (found[0].tool, found[0].root.as_str()),
        (Tool::SwiftPm, "ios/.build")
    );
    remove(&t.root, &found[0]).unwrap();
    assert!(!build.join("arm64-apple-macosx/debug").exists());
    assert!(build.join("arm64-apple-macosx/release/App").exists());
    assert!(build.join("checkouts/lib/file").exists());
}

#[test]
fn a_survey_that_runs_out_of_time_is_no_number() {
    let t = tree();
    for n in 0..600 {
        fs::write(t.root.join("target/debug/deps").join(format!("f{n}")), "x").unwrap();
    }
    let now = std::time::Instant::now();
    assert!(survey(&t.root.join("target/debug/deps"), Tool::Cargo, Some(now)).is_err());
    assert!(survey(&t.root.join("target/debug/deps"), Tool::Cargo, None).is_ok());
}

fn item(hours: u64, gb: u64) -> Item {
    Item {
        idle: Duration::from_secs(hours * 3600),
        bytes: Some(gb * GB),
        floor: MIN_IDLE,
        disk_low: false,
    }
}

fn low(mut item: Item) -> Item {
    item.disk_low = true;
    item
}

fn policy(budget: Option<u64>) -> Policy {
    Policy {
        after: Duration::from_secs(24 * 3600),
        budget: budget.map(|gb| gb * GB),
    }
}

#[test]
fn age_budget_and_a_low_disk_choose_the_oldest_first() {
    let items = [item(23, 10), item(25, 10), item(30, 10)];
    assert_eq!(
        choose(&items, &policy(None)),
        [(2, Why::Idle), (1, Why::Idle)]
    );
    // 90 GB idle over a limit of 50: down to 40, oldest first, never the one used an hour ago.
    let items = [item(1, 10), item(3, 30), item(9, 30), item(5, 20)];
    assert_eq!(
        choose(&items, &policy(Some(50))),
        [(2, Why::OverBudget), (3, Why::OverBudget)]
    );
    assert_eq!(choose(&items, &policy(Some(90))), []);
    // Output that may not go yet pushes nothing else out.
    let items = [item(1, 100), item(3, 10)];
    assert_eq!(choose(&items, &policy(Some(50))), []);
    // What goes for its age does not count against the others.
    let items = [item(30, 60), item(5, 40)];
    assert_eq!(choose(&items, &policy(Some(50))), [(0, Why::Idle)]);
    // Only what is on the low disk, and never within two hours.
    let items = [low(item(1, 10)), low(item(3, 10)), item(9, 10)];
    assert_eq!(choose(&items, &policy(None)), [(1, Why::DiskLow)]);
}

#[test]
fn unseen_builds_wait_a_day_and_unknown_sizes_only_age() {
    let mut swift = item(23, 90);
    swift.floor = MIN_IDLE_UNSEEN;
    swift.disk_low = true;
    assert_eq!(choose(&[swift], &policy(Some(1))), []);
    // Also when the set time is shorter than a day.
    let mut short = policy(None);
    short.after = MIN_IDLE;
    assert_eq!(choose(&[swift], &short), []);
    swift.idle = Duration::from_secs(24 * 3600);
    assert_eq!(choose(&[swift], &short), [(0, Why::Idle)]);
    let mut unknown = item(5, 0);
    unknown.bytes = None;
    assert_eq!(choose(&[unknown], &policy(Some(1))), []);
    unknown.idle = Duration::from_secs(25 * 3600);
    assert_eq!(choose(&[unknown], &policy(Some(1))), [(0, Why::Idle)]);
}

#[test]
fn a_release_waits_three_days_whatever_the_sizes() {
    let mut release = low(item(71, 90));
    release.floor = MIN_IDLE_RELEASE;
    assert_eq!(choose(&[release], &policy(Some(1))), []);
    release.idle = Duration::from_secs(72 * 3600);
    assert_eq!(choose(&[release], &policy(Some(1))), [(0, Why::Idle)]);
}

#[test]
fn pressure_puts_a_look_off_for_an_hour_and_never_on_a_low_disk() {
    let mut held = 0;
    let looks: Vec<bool> = (0..8)
        .map(|_| super::waits(&mut held, true, false))
        .collect();
    assert_eq!(looks, [true, true, true, true, true, true, false, true]);
    assert!(!super::waits(&mut held, true, true));
    assert!(!super::waits(&mut held, false, false));
    assert_eq!(held, 0);
}

#[test]
fn output_that_cannot_go_no_longer_pushes_the_others_out() {
    // 80 GB over a limit of 50.
    let items = || vec![Some(item(9, 35)), Some(item(5, 25)), Some(item(3, 20))];
    let mut planner = Planner::new(items(), policy(Some(50)));
    assert_eq!(planner.next(), Some((0, Why::OverBudget)));
    // It went: on to four fifths of the limit.
    assert_eq!(planner.next(), Some((1, Why::OverBudget)));
    assert_eq!(planner.next(), None);
    // It stayed: the 45 left that can go are within the limit.
    let mut planner = Planner::new(items(), policy(Some(50)));
    assert_eq!(planner.next(), Some((0, Why::OverBudget)));
    planner.refused();
    assert_eq!(planner.next(), None);
    // One known to be in use from the start is never offered nor counted.
    let items = vec![None, Some(item(5, 25)), Some(item(3, 20))];
    assert_eq!(Planner::new(items, policy(Some(50))).next(), None);
}
