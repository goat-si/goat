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
