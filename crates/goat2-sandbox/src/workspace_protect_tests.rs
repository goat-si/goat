use super::*;
use crate::error::SandboxError;

fn policy(write_paths: &[PathBuf]) -> SandboxPolicy {
    SandboxPolicy {
        write_paths: write_paths.to_vec(),
        ..Default::default()
    }
}

fn tempdir() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(dir.path()).unwrap();
    (dir, base)
}

/// The parts of a repository git looks for.
fn make_git_dir(dir: &Path) {
    for name in ["objects", "refs", "hooks", "info"] {
        std::fs::create_dir_all(dir.join(name)).unwrap();
    }
    std::fs::write(dir.join("HEAD"), "ref: refs/heads/trunk\n").unwrap();
    std::fs::write(dir.join("config"), "").unwrap();
}

/// "path" in the one form the resolver answers with.
fn in_answer(path: &Path) -> PathBuf {
    real_root(path).unwrap()
}

fn state_of(protection: &WorkspaceProtection, path: &Path) -> Option<ProtectedState> {
    #[cfg(windows)]
    let real = in_answer(path);
    #[cfg(windows)]
    let path = real.as_path();
    protection
        .read_only
        .iter()
        .find(|entry| entry.path == path)
        .map(|entry| entry.state)
}

#[test]
fn names_of_control_paths_are_never_writable() {
    for path in [
        "/ws/.git/hooks",
        "/ws/.git/hooks/pre-commit",
        "/ws/.GIT/Config",
        "/ws/.git/config.worktree",
        "/ws/.git/commondir",
        "/ws/.git/info/attributes",
        "/ws/.git/worktrees/x/gitdir",
        "/ws/.git/worktrees/x/commondir",
        "/ws/.claude",
        "/ws/.cursor/",
        r"C:\ws\.git\hooks",
        r"C:\ws\.GOAT2",
    ] {
        assert!(names_protected_path(Path::new(path)), "{path}");
        let err = policy(&[PathBuf::from(path)]).validate().unwrap_err();
        let SandboxError::InvalidPath { field, .. } = err else {
            panic!("{path}: {err}");
        };
        assert_eq!(field, "write_paths", "{path}");
    }
    for path in [
        "/ws",
        "/ws/.git",
        "/ws/.git/worktrees/x",
        "/ws/.git/objects",
        "/ws/.github/hooks",
        "/home/a/.goat2/worktrees/p/w",
        "/ws/config",
    ] {
        assert!(!names_protected_path(Path::new(path)), "{path}");
    }
}

#[test]
fn a_main_checkout_protects_control_files_and_pins_the_folders_above_them() {
    let (_dir, base) = tempdir();
    let ws = base.join("ws");
    let git = ws.join(".git");
    make_git_dir(&git);
    let entry = git.join("worktrees/one");
    std::fs::create_dir_all(&entry).unwrap();
    std::fs::write(entry.join("commondir"), "../..\n").unwrap();
    std::fs::write(entry.join("gitdir"), "/elsewhere/.git\n").unwrap();
    let broken = git.join("worktrees/broken");
    std::fs::create_dir(&broken).unwrap();

    let found = resolve_workspace_protection(&policy(std::slice::from_ref(&ws))).unwrap();
    for path in [
        git.join("hooks"),
        git.join("config"),
        entry.join("commondir"),
        entry.join("gitdir"),
        broken,
    ] {
        assert_eq!(
            state_of(&found, &path),
            Some(ProtectedState::Present),
            "{path:?}"
        );
    }
    let missing = |placeholder| Some(ProtectedState::Missing(Some(placeholder)));
    assert_eq!(
        state_of(&found, &git.join("commondir")),
        missing(Placeholder::SelfCommonDir)
    );
    for path in [
        git.join("config.worktree"),
        git.join("info/attributes"),
        entry.join("config.worktree"),
    ] {
        assert_eq!(
            state_of(&found, &path),
            missing(Placeholder::EmptyFile),
            "{path:?}"
        );
    }
    for name in SETTINGS_DIRS {
        assert_eq!(
            state_of(&found, &ws.join(name)),
            missing(Placeholder::EmptyDir)
        );
    }
    let pins: BTreeSet<PathBuf> = found.pinned_dirs.iter().cloned().collect();
    let expected = [
        &git,
        &git.join("info"),
        &git.join("objects"),
        &git.join("refs"),
        &git.join("worktrees"),
        &entry,
    ];
    assert_eq!(
        pins,
        expected.into_iter().map(|path| in_answer(path)).collect()
    );
    assert_eq!(found.pinned_dirs[0], in_answer(&git), "parents come first");
    // Git keeps working: none of its own files is read-only.
    for name in ["HEAD", "index", "objects", "refs", "logs"] {
        assert_eq!(state_of(&found, &git.join(name)), None);
    }
}

#[test]
fn a_git_file_protects_itself_and_its_writable_git_folders() {
    let (_dir, base) = tempdir();
    let common = base.join("main/.git");
    make_git_dir(&common);
    let entry = common.join("worktrees/ws");
    std::fs::create_dir_all(&entry).unwrap();
    std::fs::write(entry.join("HEAD"), "ref: refs/heads/ws\n").unwrap();
    std::fs::write(entry.join("commondir"), "../..\n").unwrap();
    std::fs::write(entry.join("gitdir"), base.join("ws/.git").to_str().unwrap()).unwrap();
    let ws = base.join("ws");
    std::fs::create_dir(&ws).unwrap();
    let pointer = ws.join(".git");
    std::fs::write(&pointer, format!("gitdir: {}\n", entry.display())).unwrap();

    // Only the worktree is writable: its git folders cannot change anyway.
    let alone = resolve_workspace_protection(&policy(std::slice::from_ref(&ws))).unwrap();
    assert_eq!(state_of(&alone, &pointer), Some(ProtectedState::Present));
    assert_eq!(state_of(&alone, &entry.join("commondir")), None);

    let with_git = resolve_workspace_protection(&policy(&[ws.clone(), entry.clone()])).unwrap();
    for name in ["commondir", "gitdir"] {
        assert_eq!(
            state_of(&with_git, &entry.join(name)),
            Some(ProtectedState::Present)
        );
    }
    assert_eq!(
        state_of(&with_git, &entry.join("hooks")),
        Some(ProtectedState::Missing(None))
    );
    assert_eq!(state_of(&with_git, &common.join("hooks")), None);

    let everything = resolve_workspace_protection(&policy(std::slice::from_ref(&base))).unwrap();
    assert_eq!(
        state_of(&everything, &base.join(".git")),
        Some(ProtectedState::Missing(Some(Placeholder::EmptyDir)))
    );
    let both = resolve_workspace_protection(&policy(&[ws, base.join("main")])).unwrap();
    assert_eq!(
        state_of(&both, &common.join("hooks")),
        Some(ProtectedState::Present)
    );

    // Anything else in the file protects the file alone.
    std::fs::write(&pointer, "nonsense").unwrap();
    let nonsense = resolve_workspace_protection(&policy(&[base.join("ws")])).unwrap();
    assert_eq!(state_of(&nonsense, &pointer), Some(ProtectedState::Present));
}

#[test]
fn a_git_folder_without_a_head_is_read_only_as_a_whole() {
    let (_dir, base) = tempdir();
    std::fs::create_dir(base.join(".git")).unwrap();
    let found = resolve_workspace_protection(&policy(std::slice::from_ref(&base))).unwrap();
    assert_eq!(
        state_of(&found, &base.join(".git")),
        Some(ProtectedState::Present)
    );
    assert!(found.pinned_dirs.is_empty());
}

#[test]
fn more_worktrees_than_the_limit_are_refused() {
    let (_dir, base) = tempdir();
    make_git_dir(&base.join(".git"));
    let folder = base.join(".git/worktrees");
    for i in 0..MAX_PROTECTED_WORKTREE_ENTRIES {
        std::fs::create_dir_all(folder.join(i.to_string())).unwrap();
    }
    assert!(resolve_workspace_protection(&policy(std::slice::from_ref(&base))).is_ok());
    std::fs::create_dir(folder.join("one-more")).unwrap();
    let err = resolve_workspace_protection(&policy(&[base])).unwrap_err();
    assert!(err.to_string().contains("more than 512"), "{err}");
}

#[cfg(unix)]
#[test]
fn a_write_path_cannot_reach_a_protected_folder_through_a_link() {
    let (_dir, base) = tempdir();
    std::fs::create_dir_all(base.join("agent/inner")).unwrap();
    std::os::unix::fs::symlink("agent", base.join(".claude")).unwrap();
    let paths = [base.clone(), base.join("agent/inner")];
    let err = resolve_workspace_protection(&policy(&paths)).unwrap_err();
    assert!(
        matches!(
            err,
            SandboxError::InvalidPath {
                field: "write_paths",
                ..
            }
        ),
        "{err}"
    );

    // A link that leaves the writable root needs only itself protected.
    let (_other, outside) = tempdir();
    std::os::unix::fs::symlink(&outside, base.join(".cursor")).unwrap();
    let found = resolve_workspace_protection(&policy(std::slice::from_ref(&base))).unwrap();
    assert_eq!(
        state_of(&found, &base.join(".cursor")),
        Some(ProtectedState::Link)
    );
    assert_eq!(state_of(&found, &outside), None);
}

#[test]
fn scratch_folders_are_exact_write_paths() {
    let (_dir, base) = tempdir();
    let mut run = policy(std::slice::from_ref(&base));
    run.scratch_paths = vec![base.join("other")];
    let err = run.validate().unwrap_err();
    assert!(
        matches!(
            err,
            SandboxError::InvalidPath {
                field: "scratch_paths",
                ..
            }
        ),
        "{err}"
    );
    run.scratch_paths = vec![base.clone()];
    assert!(resolve_workspace_protection(&run).unwrap().is_empty());
    std::fs::create_dir(base.join(".claude")).unwrap();
    assert!(resolve_workspace_protection(&run).is_err());
}

/// One folder has several names on Windows. Whichever the policy and git use, the same files are protected.
#[cfg(windows)]
#[test]
fn every_way_to_write_a_windows_path_protects_the_same_files() {
    let (_dir, base) = tempdir();
    let ws = base.join("Work");
    let kept = base.join("Work/Kept.git");
    make_git_dir(&kept);
    let plain = in_answer(&ws);
    assert!(!plain.to_str().unwrap().starts_with(r"\\?\"), "{plain:?}");
    let shouted = PathBuf::from(plain.to_str().unwrap().to_uppercase());
    let pointers = [kept.clone(), in_answer(&kept), shouted.join("KEPT.GIT")];
    for pointer in &pointers {
        std::fs::write(ws.join(".git"), format!("gitdir: {}\n", pointer.display())).unwrap();
        for root in [&ws, &plain, &shouted] {
            let run = policy(std::slice::from_ref(root));
            let found = resolve_workspace_protection(&run).unwrap();
            for name in ["hooks", "config"] {
                let state = state_of(&found, &kept.join(name));
                assert_eq!(state, Some(ProtectedState::Present), "{pointer:?} {root:?}");
            }
            // In a container the folder is protected as a whole, whatever its name is.
            let found = resolve_container_protection(&run).unwrap();
            assert_eq!(state_of(&found, &kept), Some(ProtectedState::Present));
            assert_eq!(state_of(&found, &kept.join("config")), None);
        }
    }
    assert!(resolve_container_protection(&policy(&[kept])).is_err());
}

#[cfg(not(windows))]
#[test]
fn windows_paths_are_planned_on_other_systems() {
    let found = resolve_workspace_protection(&policy(&[PathBuf::from(r"C:\ws")])).unwrap();
    let paths: Vec<&str> = found
        .read_only
        .iter()
        .filter_map(|e| e.path.to_str())
        .collect();
    assert_eq!(
        paths,
        [
            r"C:\ws\.claude",
            r"C:\ws\.cursor",
            r"C:\ws\.git",
            r"C:\ws\.goat2"
        ]
    );
}
