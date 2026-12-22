use super::*;
use std::process::Command;

fn git(cwd: &Path, args: &[&str], extra_env: &[(&str, &str)]) -> String {
    let mut cmd = Command::new("git");
    cmd.current_dir(cwd).args(args);
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    let out = cmd.output().expect("spawn git");
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn init_repo(dir: &Path) {
    git(dir, &["init", "-b", "main"], &[]);
    git(dir, &["config", "user.name", "Test"], &[]);
    git(dir, &["config", "user.email", "test@example.com"], &[]);
    fs::write(dir.join("hello.txt"), b"v1\n").unwrap();
    git(dir, &["add", "hello.txt"], &[]);
    git(dir, &["commit", "-m", "init"], &[]);
}

#[test]
fn isolates_index_without_lock_contention_sets_0600_and_cleans_up_on_drop() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    init_repo(&repo);

    // Hold `.git/index.lock` in the real repo so any unisolated write/write-tree would fail.
    let live_lock = repo.join(".git").join("index.lock");
    fs::write(&live_lock, b"held by another process").unwrap();
    let live_index_before = fs::read(repo.join(".git").join("index")).unwrap();

    let temp_path;
    let temp_dir;
    {
        let isolated = IsolatedGitIndex::for_repo(&repo).expect("create isolated index");
        assert!(isolated.source_existed());
        temp_path = isolated.path();
        temp_dir = isolated.temp_dir.clone();
        assert!(temp_path.is_file());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let file_mode = fs::metadata(&temp_path).unwrap().permissions().mode() & 0o777;
            let dir_mode = fs::metadata(&temp_dir).unwrap().permissions().mode() & 0o777;
            assert_eq!(file_mode, 0o600, "isolated index file must be 0600");
            assert_eq!(dir_mode, 0o700, "isolated index dir must be 0700");
        }

        // Write a new file and run `git add` + `git write-tree` + `git status` against the
        // isolated index while `.git/index.lock` is held in the live repo.
        fs::write(repo.join("untracked.txt"), b"probe\n").unwrap();
        let (k, v) = isolated.env_pair();
        assert_eq!(k, "GIT_INDEX_FILE");
        let status = git(&repo, &["status", "--porcelain"], &[(&k, &v)]);
        assert!(status.contains("?? untracked.txt"), "{status}");
        let tree_before = git(&repo, &["write-tree"], &[(&k, &v)]);
        git(&repo, &["add", "untracked.txt"], &[(&k, &v)]);
        let tree_after = git(&repo, &["write-tree"], &[(&k, &v)]);
        assert_ne!(tree_before, tree_after);
    }

    // Guard dropped: temp file and temp dir are gone; live index & lock untouched.
    assert!(!temp_path.exists(), "temp index must be removed on Drop");
    assert!(!temp_dir.exists(), "temp dir must be removed on Drop");
    assert!(
        live_lock.exists(),
        "live .git/index.lock must remain untouched"
    );
    assert_eq!(
        fs::read(repo.join(".git").join("index")).unwrap(),
        live_index_before,
        "live .git/index must not be mutated"
    );
}

#[test]
fn resolves_linked_worktree_gitdir_pointer_and_unborn_repo_and_rejects_symlinks() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("main-repo");
    let wt = tmp.path().join("linked-wt");
    fs::create_dir_all(&repo).unwrap();
    init_repo(&repo);
    git(
        &repo,
        &["worktree", "add", "-b", "wt-branch", wt.to_str().unwrap()],
        &[],
    );

    // Linked worktree `.git` is a regular file with `gitdir: ...`.
    assert!(wt.join(".git").is_file());
    {
        let isolated = IsolatedGitIndex::for_repo(&wt).expect("worktree isolated index");
        assert!(isolated.source_existed());
        let (k, v) = isolated.env_pair();
        let tree = git(&wt, &["write-tree"], &[(&k, &v)]);
        assert_eq!(tree.len(), 40);
    }

    // Unborn repository (no `.git/index` yet) succeeds with `source_existed() == false`.
    let unborn = tmp.path().join("unborn");
    fs::create_dir_all(&unborn).unwrap();
    git(&unborn, &["init", "-b", "main"], &[]);
    {
        let isolated = IsolatedGitIndex::for_repo(&unborn).expect("unborn repo isolated index");
        assert!(!isolated.source_existed());
        assert!(!isolated.path().exists());
        let (k, v) = isolated.env_pair();
        let status = git(&unborn, &["status", "--porcelain"], &[(&k, &v)]);
        assert!(status.is_empty());
    }

    // Symlinked `.git` and symlinked `.git/index` are rejected fail-closed.
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let sym_dotgit = tmp.path().join("sym-dotgit");
        fs::create_dir_all(&sym_dotgit).unwrap();
        symlink(repo.join(".git"), sym_dotgit.join(".git")).unwrap();
        assert_eq!(
            IsolatedGitIndex::for_repo(&sym_dotgit).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );

        let sym_index = tmp.path().join("sym-index");
        fs::create_dir_all(sym_index.join(".git")).unwrap();
        symlink(
            repo.join(".git").join("index"),
            sym_index.join(".git").join("index"),
        )
        .unwrap();
        assert!(IsolatedGitIndex::for_repo(&sym_index).is_err());
    }
}

fn index_of(repo: &Path) -> PathBuf {
    repo.join(".git").join("index")
}

/// The `sharedindex.*` files in `dir`.
fn shared_files(dir: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            name.starts_with("sharedindex.")
        })
        .collect();
    found.sort();
    found
}

/// A repository with a split index: the entries in the shared file, one later change in the index.
fn split_repo(dir: &Path, init_args: &[&str], version: &str) {
    fs::create_dir_all(dir).unwrap();
    let mut init = vec!["init", "-b", "main"];
    init.extend(init_args);
    git(dir, &init, &[]);
    git(dir, &["config", "user.name", "Test"], &[]);
    git(dir, &["config", "user.email", "test@example.com"], &[]);
    git(dir, &["config", "splitIndex.maxPercentChange", "100"], &[]);
    let nested = dir.join("d".repeat(200)).join("e".repeat(200));
    fs::create_dir_all(&nested).unwrap();
    for n in 0..12 {
        fs::write(dir.join(format!("file-{n}.txt")), format!("{n}\n")).unwrap();
        fs::write(nested.join(format!("{n}-{}", "f".repeat(n))), "x\n").unwrap();
    }
    git(dir, &["add", "."], &[]);
    git(dir, &["update-index", "--index-version", version], &[]);
    git(dir, &["update-index", "--split-index"], &[]);
    fs::write(dir.join("later.txt"), "later\n").unwrap();
    git(dir, &["add", "later.txt"], &[]);
    assert_eq!(shared_files(&dir.join(".git")).len(), 1, "a split index");
}

/// Every file git keeps for the index of `repo`, with its bytes.
fn live_state(repo: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut paths = shared_files(&repo.join(".git"));
    paths.push(index_of(repo));
    paths
        .into_iter()
        .map(|path| (path.clone(), fs::read(path).unwrap()))
        .collect()
}

fn is_empty(dir: &Path) -> bool {
    fs::read_dir(dir).unwrap().next().is_none()
}

#[test]
fn copies_the_shared_index_of_a_split_index_and_removes_it_on_drop() {
    let tmp = tempfile::tempdir().unwrap();
    let scratch = tmp.path().join("scratch");
    for (name, init_args, version) in [
        ("v2", &[][..], "2"),
        ("v4", &[], "4"),
        ("sha256", &["--object-format=sha256"], "2"),
        ("sha256-v4", &["--object-format=sha256"], "4"),
    ] {
        let repo = tmp.path().join(name);
        split_repo(&repo, init_args, version);
        let expected = git(&repo, &["write-tree"], &[]);
        let files = git(&repo, &["ls-files", "-s"], &[]);
        let before = live_state(&repo);
        let shared = shared_files(&repo.join(".git")).remove(0);

        let isolated = IsolatedGitIndex::for_repo_in(&repo, &scratch).expect("isolate");
        let copy = isolated.temp_dir.join(shared.file_name().unwrap());
        assert_eq!(fs::read(&copy).unwrap(), fs::read(&shared).unwrap());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&copy).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "{name}");
        }

        // Git prunes the live shared index: the copy still answers for every entry.
        let aside = tmp.path().join("aside");
        fs::rename(&shared, &aside).unwrap();
        let (k, v) = isolated.env_pair();
        assert_eq!(git(&repo, &["ls-files", "-s"], &[(&k, &v)]), files);
        assert_eq!(git(&repo, &["write-tree"], &[(&k, &v)]), expected);
        fs::rename(&aside, &shared).unwrap();
        assert_eq!(live_state(&repo), before, "{name}");

        drop(isolated);
        assert!(is_empty(&scratch), "{name}: nothing is left behind");
    }
}

#[test]
fn an_index_that_is_no_longer_split_needs_no_shared_index() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    split_repo(&repo, &[], "2");
    git(&repo, &["update-index", "--no-split-index"], &[]);
    // The old shared index stays until git expires it.
    assert_eq!(shared_files(&repo.join(".git")).len(), 1);
    let isolated = IsolatedGitIndex::for_repo(&repo).expect("isolate");
    assert!(shared_files(&isolated.temp_dir).is_empty());
}

#[test]
fn writes_with_the_no_split_options_leave_the_live_git_directory_alone() {
    let tmp = tempfile::tempdir().unwrap();
    let plain = tmp.path().join("plain");
    fs::create_dir_all(&plain).unwrap();
    init_repo(&plain);
    let split = tmp.path().join("split");
    split_repo(&split, &[], "2");
    for repo in [&plain, &split] {
        git(repo, &["config", "core.splitIndex", "true"], &[]);
        git(
            repo,
            &["config", "splitIndex.sharedIndexExpire", "now"],
            &[],
        );
        let before = live_state(repo);
        let isolated = IsolatedGitIndex::for_repo(repo).expect("isolate");
        let (k, v) = isolated.env_pair();
        fs::write(repo.join("new.txt"), "new\n").unwrap();
        let mut add = NO_SPLIT_INDEX.to_vec();
        add.extend(["add", "-A"]);
        git(repo, &add, &[(&k, &v)]);
        let listed = git(repo, &["ls-files", "new.txt"], &[(&k, &v)]);
        assert_eq!(listed, "new.txt");
        assert_eq!(live_state(repo), before);
    }
}

#[test]
fn a_shared_index_that_is_missing_or_not_a_plain_file_fails_and_leaves_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let scratch = tmp.path().join("scratch");
    let repo = tmp.path().join("repo");
    split_repo(&repo, &[], "2");
    let shared = shared_files(&repo.join(".git")).remove(0);
    let aside = tmp.path().join("aside");
    fs::rename(&shared, &aside).unwrap();
    // A lock nobody releases: the retry waits a bounded time, then the error comes back.
    let lock = repo.join(".git").join("index.lock");
    fs::write(&lock, b"held").unwrap();
    let live = fs::read(index_of(&repo)).unwrap();

    let missing = IsolatedGitIndex::for_repo_in(&repo, &scratch).unwrap_err();
    assert_eq!(missing.kind(), io::ErrorKind::NotFound);
    assert!(missing.to_string().contains("sharedindex."), "{missing}");
    assert!(is_empty(&scratch));

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&aside, &shared).unwrap();
        assert!(IsolatedGitIndex::for_repo_in(&repo, &scratch).is_err());
        assert!(is_empty(&scratch), "a symlink is not followed");
        fs::remove_file(&shared).unwrap();
        // A FIFO would block a reader that waits for its writer.
        let made = Command::new("mkfifo").arg(&shared).status().unwrap();
        assert!(made.success());
        let fifo = IsolatedGitIndex::for_repo_in(&repo, &scratch).unwrap_err();
        assert_eq!(fifo.kind(), io::ErrorKind::InvalidData);
        assert!(is_empty(&scratch));
        fs::remove_file(&shared).unwrap();
    }
    fs::create_dir(&shared).unwrap();
    assert!(IsolatedGitIndex::for_repo_in(&repo, &scratch).is_err());
    assert!(is_empty(&scratch));
    assert_eq!(fs::read(index_of(&repo)).unwrap(), live);
    assert_eq!(fs::read(&lock).unwrap(), b"held");
}

/// Git removed the shared index the copied index named and is about to rename `index.lock` over the
/// index: the retry reads the new pair.
#[test]
fn a_git_that_replaces_the_split_index_meanwhile_is_retried_once() {
    let tmp = tempfile::tempdir().unwrap();
    let scratch = tmp.path().join("scratch");
    let repo = tmp.path().join("repo");
    split_repo(&repo, &[], "2");
    let expected = git(&repo, &["write-tree"], &[]);
    let git_dir = repo.join(".git");
    // The state in the middle of git's update: the new index is complete but still the lock file.
    let old_index = fs::read(index_of(&repo)).unwrap();
    git(&repo, &["update-index", "--no-split-index"], &[]);
    let lock = git_dir.join("index.lock");
    fs::rename(index_of(&repo), &lock).unwrap();
    fs::write(index_of(&repo), old_index).unwrap();
    fs::remove_file(shared_files(&git_dir).remove(0)).unwrap();

    let isolated = std::thread::scope(|scope| {
        scope.spawn(|| {
            // Git commits once the first attempt has made its private folder and copied the index.
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            let copied = || {
                fs::read_dir(&scratch).is_ok_and(|mut dirs| {
                    dirs.any(|dir| dir.is_ok_and(|dir| dir.path().join("index").exists()))
                })
            };
            while !copied() && std::time::Instant::now() < deadline {
                std::thread::yield_now();
            }
            fs::rename(&lock, index_of(&repo)).unwrap();
        });
        IsolatedGitIndex::for_repo_in(&repo, &scratch)
    })
    .expect("the retry succeeds");
    let (k, v) = isolated.env_pair();
    assert_eq!(git(&repo, &["write-tree"], &[(&k, &v)]), expected);
    drop(isolated);
    assert!(is_empty(&scratch));
}
