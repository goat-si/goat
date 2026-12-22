//! The workspace's git status for the Files tree's colours (lane P3-F, PRD part3/files.md "git status
//! colours"; GOAT 1's tree dimmed only ignored files, FileBrowserPanel.tsx:531 @916b5ccc1b2).
//!
//! One `git status --porcelain=v2 -z` for the folder, run with v1's git bounds ([run_git]: 10 s,
//! 16 MiB) and `--no-optional-locks` so it never takes the index lock an agent's git may want. It is
//! a separate read from the listing: a folder lists without waiting for git (PRD: first tree paint
//! within 200 ms in a 25,000-file repository), and the colours arrive after.

use goat2_contracts::{
    WorkspaceGitStatus, WorkspaceGitStatusEntry, WorkspaceGitStatusList, limits,
};

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use super::ignore_rules::{
    GIT_OUTPUT_MAX, ReadFailure, Repo, read_command, run_git, run_read, run_read_within,
    with_git_deadline,
};
use super::paths::{FilesError, normalize_root};

/// [WorkspaceGitStatusList::degraded_reason] when new files were not looked for across the WSL bridge.
const CROSS_MOUNT_SLOW: &str = "wsl_cross_mount_slow";
/// The second try across the bridge, without the walk for new files.
const CROSS_MOUNT_RETRY: Duration = Duration::from_secs(15);
/// All git reads of one answer across the bridge. The client waits a little longer
/// (packages/goat2-client `workspaceGitStatusTimeoutMs`).
const CROSS_MOUNT_TOTAL: Duration = Duration::from_secs(50);

/// `git status` across the bridge: once in full, and only when that ran out of time once more
/// without the walk for new files. Any other failure is final. The flag says the second one answered.
fn slow_status(
    mut run: impl FnMut(&str, Duration) -> Result<(i32, Vec<u8>), ReadFailure>,
) -> Option<(i32, Vec<u8>, bool)> {
    match run(
        "--untracked-files=normal",
        goat2_host_kit::wsl::CROSS_MOUNT_GIT_TIMEOUT,
    ) {
        Ok((code, out)) => Some((code, out, false)),
        Err(ReadFailure::Failed) => None,
        Err(ReadFailure::TimedOut) => run("--untracked-files=no", CROSS_MOUNT_RETRY)
            .ok()
            .map(|(code, out)| (code, out, true)),
    }
}

/// Git status may run clean/process drivers selected by attributes. Driver names are
/// arbitrary, so enumerating config and overriding individual names is racy. Give
/// status a private git dir containing only data, never the repository's config.
/// Keep the checkout's own index and shared object store for linked worktrees.
fn read_status(root: &std::path::Path, slow: bool) -> Option<(i32, Vec<u8>, bool)> {
    use std::fs;
    let repo = Repo::discover(root)?;
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    let private = builder.prefix("goat-status-").tempdir().ok()?;
    let dir = private.path();
    fs::create_dir(dir.join("refs")).ok()?;
    let (code, head) = run_git(
        &repo.workdir,
        &["rev-parse", "--verify", "--quiet", "HEAD"],
        None,
    )?;
    match code {
        0 if head.len() == 2 * repo.hash_len + 1
            && head.ends_with(b"\n")
            && head[..head.len() - 1].iter().all(u8::is_ascii_hexdigit) =>
        {
            fs::write(dir.join("HEAD"), head).ok()?
        }
        // Unborn branch.
        1 => fs::write(dir.join("HEAD"), b"ref: refs/heads/unborn\n").ok()?,
        _ => return None,
    }
    if repo.hash_len == 32 {
        fs::write(
            dir.join("config"),
            b"[core]\nrepositoryformatversion = 1\n[extensions]\nobjectFormat = sha256\n",
        )
        .ok()?;
    }
    copy_exclude(&repo, dir)?;
    let mut excludes = std::ffi::OsString::from("core.excludesFile=");
    if let Some(path) = &repo.excludes_file {
        excludes.push(path);
    }
    let status = |untracked: &str| {
        let mut command = read_command(root);
        command
            .env("GIT_CONFIG_GLOBAL", dir.join("empty-global"))
            .env("GIT_DIR", dir)
            .env("GIT_WORK_TREE", &repo.workdir)
            .env("GIT_INDEX_FILE", repo.git_dir.join("index"))
            .env("GIT_OBJECT_DIRECTORY", repo.common_dir.join("objects"))
            .args([
                "-c",
                if repo.ignore_case {
                    "core.ignoreCase=true"
                } else {
                    "core.ignoreCase=false"
                },
            ]);
        if slow {
            command.args(["-c", "core.preloadIndex=true"]);
        }
        command.arg("-c").arg(&excludes).args([
            "status",
            "--porcelain=v2",
            "-z",
            untracked,
            "--ignore-submodules=all",
            "--",
            ".",
        ]);
        command
    };
    if slow {
        slow_status(|untracked, limit| run_read_within(&mut status(untracked), None, limit))
    } else {
        run_read(&mut status("--untracked-files=normal"), None)
            .map(|(code, out)| (code, out, false))
    }
}

fn copy_exclude(repo: &Repo, dir: &std::path::Path) -> Option<()> {
    use std::fs;
    // Bound the one local rule file that Git normally looks up under GIT_DIR.
    // Leave .gitignore files in the checkout and core.excludesFile in place.
    let exclude = repo.common_dir.join("info/exclude");
    if exclude.is_file() {
        use std::io::Read;
        let mut options = fs::File::options();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NONBLOCK);
        }
        let file = options.open(exclude).ok()?;
        if !file.metadata().ok()?.is_file() {
            return None;
        }
        let mut rules = Vec::new();
        file.take(GIT_OUTPUT_MAX as u64 + 1)
            .read_to_end(&mut rules)
            .ok()?;
        if rules.len() > GIT_OUTPUT_MAX {
            return None;
        }
        fs::create_dir(dir.join("info")).ok()?;
        fs::write(dir.join("info/exclude"), rules).ok()?;
    }
    Some(())
}

/// The changed paths under `cwd`, relative to it. No entries when `cwd` is not in a git work tree.
/// Blocking: run on a blocking thread. Across the WSL bridge, callers of one folder share one run.
pub fn git_status(cwd: &str) -> Result<WorkspaceGitStatusList, FilesError> {
    let root = normalize_root(cwd)?;
    if goat2_host_kit::wsl::slow_git_path(&root) {
        shared(&root, || {
            with_git_deadline(CROSS_MOUNT_TOTAL, || status_of(&root, true))
        })
    } else {
        status_of(&root, false)
    }
}

type Flight = Arc<Mutex<Option<WorkspaceGitStatusList>>>;
static FLIGHTS: std::sync::OnceLock<Mutex<HashMap<PathBuf, Flight>>> = std::sync::OnceLock::new();

/// Runs `read` once for callers of `root` that arrive while it runs. They get its answer, or an
/// error when it failed. Nothing is kept for later callers.
fn shared(
    root: &std::path::Path,
    read: impl FnOnce() -> Result<WorkspaceGitStatusList, FilesError>,
) -> Result<WorkspaceGitStatusList, FilesError> {
    struct Landed<'a>(&'a std::path::Path);
    impl Drop for Landed<'_> {
        fn drop(&mut self) {
            if let Some(flights) = FLIGHTS.get() {
                flights
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(self.0);
            }
        }
    }
    let flight = Flight::default();
    // Held before the flight is visible, so whoever finds it waits for the answer.
    let mut answer = flight.lock().unwrap_or_else(PoisonError::into_inner);
    {
        let mut flights = FLIGHTS
            .get_or_init(Mutex::default)
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(running) = flights.get(root).cloned() {
            drop(flights);
            let answer = running.lock().unwrap_or_else(PoisonError::into_inner);
            return answer.clone().ok_or(FilesError::GitStatus);
        }
        flights.insert(root.to_path_buf(), Arc::clone(&flight));
    }
    let _landed = Landed(root);
    let result = read();
    *answer = result.as_ref().ok().cloned();
    result
}

fn status_of(root: &std::path::Path, slow: bool) -> Result<WorkspaceGitStatusList, FilesError> {
    let empty = WorkspaceGitStatusList {
        entries: Vec::new(),
        truncated: false,
        degraded_reason: None,
    };
    // Whether `cwd` is in a work tree, and where in it: porcelain paths are relative to the
    // repository root. Inside `.git` or a bare repository git answers "false" (and `status` would
    // fail): nothing to colour there either.
    let Some((code, out)) = run_git(
        root,
        &["rev-parse", "--is-inside-work-tree", "--show-prefix"],
        None,
    ) else {
        return Err(FilesError::GitStatus);
    };
    if code != 0 {
        // Not in a repository: nothing to colour.
        return Ok(empty);
    }
    let out = String::from_utf8_lossy(&out);
    // Line 1 is "true"; the rest is the prefix, which may itself hold a newline (a folder name can).
    let Some(("true", rest)) = out.split_once('\n') else {
        return Ok(empty);
    };
    let prefix = rest.trim_end_matches(['\n', '\r']).to_owned();
    let (code, out, degraded) = read_status(root, slow).ok_or(FilesError::GitStatus)?;
    if code != 0 {
        return Err(FilesError::GitStatus);
    }
    Ok(WorkspaceGitStatusList {
        degraded_reason: degraded.then(|| CROSS_MOUNT_SLOW.to_owned()),
        ..parse(&out, &prefix)
    })
}

/// Porcelain v2 records (git-status(1) "Porcelain Format Version 2"), NUL-separated; a rename or copy
/// record is followed by one more field, the original path.
pub(crate) fn parse(out: &[u8], prefix: &str) -> WorkspaceGitStatusList {
    let mut entries = Vec::new();
    let mut bytes = 0usize;
    let mut truncated = false;
    let mut fields = out.split(|b| *b == 0).filter(|f| !f.is_empty());
    while let Some(record) = fields.next() {
        let record = String::from_utf8_lossy(record);
        let (status, path) = match record.as_bytes().first() {
            Some(b'1') => match record.splitn(9, ' ').collect::<Vec<_>>().as_slice() {
                [_, xy, _, _, _, _, _, _, path] => (ordinary(xy), *path),
                _ => continue,
            },
            Some(b'2') => {
                fields.next(); // the original path
                match record.splitn(10, ' ').collect::<Vec<_>>().as_slice() {
                    // A copy (status.renames=copies) is a new file at its path; a rename keeps its history.
                    [_, xy, _, _, _, _, _, _, _, path] if xy.contains('C') => {
                        (WorkspaceGitStatus::Added, *path)
                    }
                    [_, _, _, _, _, _, _, _, _, path] => (WorkspaceGitStatus::Renamed, *path),
                    _ => continue,
                }
            }
            // Unmerged: changed on both sides; the tree shows it as modified.
            Some(b'u') => match record.splitn(11, ' ').collect::<Vec<_>>().as_slice() {
                [.., path] => (WorkspaceGitStatus::Modified, *path),
                _ => continue,
            },
            Some(b'?') => match record.split_once(' ') {
                Some((_, path)) => (WorkspaceGitStatus::Untracked, path),
                None => continue,
            },
            _ => continue,
        };
        let Some(relative) = path.strip_prefix(prefix) else {
            continue;
        };
        if relative.is_empty() {
            continue;
        }
        if entries.len() >= limits::WORKSPACE_GIT_STATUS_MAX_ENTRIES
            || bytes + relative.len() > limits::WORKSPACE_GIT_STATUS_MAX_PATH_BYTES
        {
            truncated = true;
            break;
        }
        bytes += relative.len();
        entries.push(WorkspaceGitStatusEntry {
            path: relative.to_owned(),
            status,
        });
    }
    WorkspaceGitStatusList {
        entries,
        truncated,
        degraded_reason: None,
    }
}

/// An ordinary change's `XY` (index, work tree): added in the index unless since deleted, deleted
/// on either side, otherwise modified (content, mode or type).
fn ordinary(xy: &str) -> WorkspaceGitStatus {
    let mut chars = xy.chars();
    let (x, y) = (chars.next().unwrap_or('.'), chars.next().unwrap_or('.'));
    if x == 'D' || y == 'D' {
        WorkspaceGitStatus::Deleted
    } else if x == 'A' {
        WorkspaceGitStatus::Added
    } else {
        WorkspaceGitStatus::Modified
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &str, status: WorkspaceGitStatus) -> WorkspaceGitStatusEntry {
        WorkspaceGitStatusEntry {
            path: path.to_owned(),
            status,
        }
    }

    #[test]
    fn porcelain_records_map_to_tree_statuses_under_the_prefix() {
        let h = "0000000000000000000000000000000000000000";
        let out = [
            format!("1 .M N... 100644 100644 100644 {h} {h} sub/a file.txt"),
            format!("2 R. N... 100644 100644 100644 {h} {h} R100 sub/b2.txt"),
            "sub/b.txt".to_owned(),
            format!("2 C. N... 100644 100644 100644 {h} {h} C100 sub/copy.txt"),
            "sub/a file.txt".to_owned(),
            format!("1 D. N... 100644 000000 000000 {h} {h} sub/deep/d.txt"),
            format!("1 A. N... 000000 100644 100644 {h} {h} sub/staged.txt"),
            format!("1 AD N... 000000 100644 000000 {h} {h} sub/gone.txt"),
            format!("u UU N... 100644 100644 100644 100644 {h} {h} {h} sub/both.txt"),
            "? sub/newdir/".to_owned(),
            format!("1 .M N... 100644 100644 100644 {h} {h} other/x.txt"),
            String::new(),
        ]
        .join("\0");
        let list = parse(out.as_bytes(), "sub/");
        use WorkspaceGitStatus::*;
        assert_eq!(
            list.entries,
            vec![
                entry("a file.txt", Modified),
                entry("b2.txt", Renamed),
                entry("copy.txt", Added),
                entry("deep/d.txt", Deleted),
                entry("staged.txt", Added),
                entry("gone.txt", Deleted),
                entry("both.txt", Modified),
                entry("newdir/", Untracked),
            ]
        );
        assert!(!list.truncated);
    }

    #[test]
    fn an_answer_stops_at_its_entry_and_byte_bounds() {
        let many: String = (0..limits::WORKSPACE_GIT_STATUS_MAX_ENTRIES + 3)
            .map(|i| format!("? f{i}\0"))
            .collect();
        let list = parse(many.as_bytes(), "");
        assert_eq!(list.entries.len(), limits::WORKSPACE_GIT_STATUS_MAX_ENTRIES);
        assert!(list.truncated);
        let long = "x".repeat(4000);
        let wide: String = (0..400).map(|i| format!("? {long}{i}\0")).collect();
        let list = parse(wide.as_bytes(), "");
        let bytes: usize = list.entries.iter().map(|e| e.path.len()).sum();
        assert!(bytes <= limits::WORKSPACE_GIT_STATUS_MAX_PATH_BYTES);
        assert!(list.truncated && list.entries.len() < 400);
    }

    fn git(dir: &std::path::Path, args: &[&str]) {
        let status = goat2_host_testkit::git()
            .args(["-c", "user.email=t@t", "-c", "user.name=t"])
            .args(args)
            .current_dir(dir)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
        // Hermetic: the machine's global excludes must not hide fixture files (lane G 2026-11-30).
        if args.first() == Some(&"init") && !args.contains(&"--bare") {
            let empty = dir.join(".git/no-global-excludes");
            std::fs::write(&empty, b"").unwrap();
            let status = goat2_host_testkit::git()
                .args(["config", "core.excludesFile"])
                .arg(&empty)
                .current_dir(dir)
                .status()
                .unwrap();
            assert!(status.success());
        }
    }

    #[test]
    fn a_slow_status_is_tried_again_once_without_new_files() {
        let mut calls = Vec::new();
        let answer = slow_status(|untracked, limit| {
            calls.push((untracked.to_owned(), limit.as_secs()));
            if calls.len() == 1 {
                Err(ReadFailure::TimedOut)
            } else {
                Ok((0, b"tracked".to_vec()))
            }
        });
        assert_eq!(answer, Some((0, b"tracked".to_vec(), true)));
        assert_eq!(
            calls,
            [
                ("--untracked-files=normal".to_owned(), 25),
                ("--untracked-files=no".to_owned(), 15),
            ]
        );
    }

    #[test]
    fn only_a_timeout_is_tried_again() {
        for first in [Err(ReadFailure::Failed), Ok((128, Vec::new()))] {
            let mut calls = 0;
            let answer = slow_status(|_, _| {
                calls += 1;
                first.clone()
            });
            assert_eq!(calls, 1);
            assert_eq!(answer, first.ok().map(|(code, out)| (code, out, false)));
        }
        let mut calls = 0;
        let answer = slow_status(|_, _| {
            calls += 1;
            Err(ReadFailure::TimedOut)
        });
        assert_eq!((answer, calls), (None, 2));
    }

    #[test]
    fn a_slow_status_reads_a_real_repository_with_and_without_new_files() {
        let repo = tempfile::tempdir().unwrap();
        let root = repo.path();
        git(root, &["init", "-q"]);
        std::fs::write(root.join("tracked"), "a").unwrap();
        git(root, &["add", "-A"]);
        git(root, &["commit", "-qm", "init"]);
        std::fs::write(root.join("tracked"), "changed").unwrap();
        std::fs::write(root.join("new"), "n").unwrap();
        let list = status_of(root, true).unwrap();
        assert_eq!(list.entries.len(), 2);
        assert_eq!(list.degraded_reason, None);
        // No time left at all: an error, never an empty list that looks clean.
        assert!(matches!(
            with_git_deadline(Duration::ZERO, || status_of(root, true)),
            Err(FilesError::GitStatus)
        ));
        assert_eq!(status_of(root, false).unwrap().entries, list.entries);
    }

    #[test]
    fn a_git_read_past_its_limit_is_a_timeout_and_other_failures_are_not() {
        let mut sleep = std::process::Command::new("git");
        sleep.args(["-c", "alias.wait=!sleep 5", "wait"]);
        assert_eq!(
            run_read_within(&mut sleep, None, Duration::from_millis(200)),
            Err(ReadFailure::TimedOut)
        );
        let mut missing = std::process::Command::new("goat2-no-such-program");
        assert_eq!(
            run_read_within(&mut missing, None, Duration::from_secs(5)),
            Err(ReadFailure::Failed)
        );
    }

    #[test]
    fn callers_of_one_folder_share_a_run_and_nothing_is_kept() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let root = std::path::Path::new("/shared-run-test");
        let runs = AtomicUsize::new(0);
        let list = || WorkspaceGitStatusList {
            entries: vec![entry("a", WorkspaceGitStatus::Added)],
            truncated: false,
            degraded_reason: None,
        };
        let (started, wait_started) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel::<()>();
        std::thread::scope(|scope| {
            let (runs, list) = (&runs, &list);
            let leader = scope.spawn(move || {
                shared(root, || {
                    runs.fetch_add(1, Ordering::SeqCst);
                    started.send(()).unwrap();
                    released.recv().unwrap();
                    Ok(list())
                })
            });
            wait_started.recv().unwrap();
            let follower = scope.spawn(|| {
                shared(root, || {
                    runs.fetch_add(1, Ordering::SeqCst);
                    Ok(list())
                })
            });
            // The map and the leader hold the flight. A third holder is the follower, waiting.
            let joined = || {
                let flights = FLIGHTS.get().unwrap().lock().unwrap();
                flights
                    .get(root)
                    .is_some_and(|flight| Arc::strong_count(flight) >= 3)
            };
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while !joined() && std::time::Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            release.send(()).unwrap();
            assert_eq!(leader.join().unwrap().unwrap(), list());
            assert_eq!(follower.join().unwrap().unwrap(), list());
        });
        assert_eq!(runs.load(Ordering::SeqCst), 1);
        assert!(matches!(
            shared(root, || Err(FilesError::GitStatus)),
            Err(FilesError::GitStatus)
        ));
        assert_eq!(shared(root, || Ok(list())).unwrap(), list());
    }

    #[test]
    fn inspection_ignores_repository_commands_and_keeps_worktree_rules() {
        use super::super::ignore_rules::git_check_ignore;
        use std::fs::write;
        let repo = tempfile::tempdir().unwrap();
        let root = repo.path();
        git(root, &["init", "-q"]);
        write(root.join("tracked"), "initial").unwrap();
        write(root.join(".gitignore"), "*.ignored\n").unwrap();
        git(root, &["add", "-A"]);
        git(root, &["commit", "-qm", "init"]);

        // A linked checkout has its own HEAD and index but shares config and objects.
        let linked = tempfile::tempdir().unwrap();
        let tree = linked.path();
        git(
            root,
            &["worktree", "add", "-q", "--detach", tree.to_str().unwrap()],
        );
        // Same size, changed timestamp: force a content comparison even on coarse filesystems.
        write(tree.join("tracked"), "updated").unwrap();
        std::fs::File::options()
            .write(true)
            .open(tree.join("tracked"))
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000))
            .unwrap();
        write(tree.join("a.ignored"), "").unwrap();
        write(tree.join(".gitattributes"), "tracked filter=inspection\n").unwrap();
        git(
            root,
            &["config", "filter.inspection.clean", "tee inspection-marker"],
        );
        git(root, &["config", "core.fsmonitor", "touch monitor-marker"]);
        git(root, &["config", "core.hooksPath", "inspection-hooks"]);
        let (code, hooks) = run_git(tree, &["config", "--get", "core.hooksPath"], None).unwrap();
        assert_eq!(code, 0);
        assert_eq!(
            String::from_utf8(hooks).unwrap().trim(),
            if cfg!(windows) { "NUL" } else { "/dev/null" }
        );

        let markers_absent = || {
            for name in ["inspection-marker", "monitor-marker"] {
                assert!(!tree.join(name).exists(), "inspection ran {name}");
            }
        };
        assert_eq!(
            git_check_ignore(tree, &["a.ignored".into(), "tracked".into()]),
            Some(vec![true, false])
        );
        markers_absent();
        let list = git_status(tree.to_str().unwrap()).unwrap();
        markers_absent();
        assert!(
            list.entries
                .contains(&entry("tracked", WorkspaceGitStatus::Modified))
        );
        assert!(!list.entries.iter().any(|e| e.path == "a.ignored"));
    }

    #[test]
    fn status_keeps_excludes_on_unborn_and_split_indexes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-q"]);
        std::fs::write(root.join(".git/info/exclude"), "local\n").unwrap();
        std::fs::write(root.join(".git/no-global-excludes"), "other\n").unwrap();
        for name in ["local", "other", "kept"] {
            std::fs::write(root.join(name), "data").unwrap();
        }
        let cwd = root.to_str().unwrap();
        assert_eq!(
            git_status(cwd).unwrap().entries,
            vec![entry("kept", WorkspaceGitStatus::Untracked)]
        );
        git(root, &["add", "kept"]);
        git(root, &["update-index", "--split-index"]);
        assert_eq!(
            git_status(cwd).unwrap().entries,
            vec![entry("kept", WorkspaceGitStatus::Added)]
        );
    }

    #[test]
    fn a_real_work_tree_reports_its_changes_relative_to_the_workspace() {
        let repo = tempfile::tempdir().unwrap();
        let root = repo.path();
        std::fs::create_dir_all(root.join("sub/deep")).unwrap();
        for (path, text) in [("sub/a.txt", "a"), ("sub/b.txt", "b"), ("top.txt", "t")] {
            std::fs::write(root.join(path), text).unwrap();
        }
        std::fs::write(root.join("sub/deep/d.txt"), "d").unwrap();
        git(root, &["init", "-q"]);
        git(root, &["add", "-A"]);
        git(root, &["commit", "-qm", "init"]);
        std::fs::write(root.join("sub/a.txt"), "changed").unwrap();
        git(root, &["mv", "sub/b.txt", "sub/b2.txt"]);
        std::fs::remove_file(root.join("sub/deep/d.txt")).unwrap();
        std::fs::write(root.join("sub/new.txt"), "n").unwrap();
        std::fs::write(root.join("top.txt"), "changed").unwrap();
        let index = std::fs::metadata(root.join(".git/index"))
            .unwrap()
            .modified()
            .unwrap();

        let sub = root.join("sub");
        let mut list = git_status(sub.to_str().unwrap()).unwrap();
        list.entries.sort_by(|a, b| a.path.cmp(&b.path));
        use WorkspaceGitStatus::*;
        assert_eq!(
            list.entries,
            vec![
                entry("a.txt", Modified),
                entry("b2.txt", Renamed),
                entry("deep/d.txt", Deleted),
                entry("new.txt", Untracked),
            ]
        );
        // Read without the index lock: git did not rewrite the index for the stat change.
        assert_eq!(
            std::fs::metadata(root.join(".git/index"))
                .unwrap()
                .modified()
                .unwrap(),
            index
        );
        let whole = git_status(root.to_str().unwrap()).unwrap();
        assert!(whole.entries.contains(&entry("top.txt", Modified)));
        assert!(whole.entries.contains(&entry("sub/a.txt", Modified)));
        // Inside .git, and a bare repository (the bare + worktrees layout): no work tree, no entries
        // (lane C review on 931a77ebb: git status fails there).
        assert_eq!(
            git_status(root.join(".git").to_str().unwrap())
                .unwrap()
                .entries,
            vec![]
        );
        let bare = tempfile::tempdir().unwrap();
        git(bare.path(), &["init", "-q", "--bare"]);
        assert_eq!(
            git_status(bare.path().to_str().unwrap()).unwrap().entries,
            vec![]
        );

        let plain = tempfile::tempdir().unwrap();
        // A folder whose name holds a newline: its prefix is "a\nb/", not "a" (lane C delta check).
        #[cfg(unix)]
        {
            let odd = root.join("a\nb");
            std::fs::create_dir(&odd).unwrap();
            // Tracked, so git lists the new file inside it (an untracked folder is listed whole).
            std::fs::write(odd.join("kept.txt"), "k").unwrap();
            git(root, &["add", "--", "a\nb/kept.txt"]);
            git(root, &["commit", "-qm", "odd"]);
            std::fs::write(odd.join("x.txt"), "x").unwrap();
            assert_eq!(
                git_status(odd.to_str().unwrap()).unwrap().entries,
                vec![entry("x.txt", Untracked)]
            );
        }
        assert_eq!(
            git_status(plain.path().to_str().unwrap()).unwrap().entries,
            vec![]
        );
        let missing = plain.path().join("nope");
        assert_eq!(
            git_status(missing.to_str().unwrap()).unwrap_err().reason(),
            "workspace_root_not_found"
        );
    }
}
