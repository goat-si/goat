use goat2_state_kernels::worktree_path_guard::*;

#[test]
fn ordinary_paths_keep_their_names() {
    let path = check_relative("  ./apps//web/./dist/ ").expect("accepted");
    assert_eq!(path.segments().collect::<Vec<_>>(), ["apps", "web", "dist"]);
    for ok in [
        "target",
        ".github",
        ".gitignore",
        "...a",
        "a.git",
        "x/git~10",
        "한국어/파일",
    ] {
        assert!(check_relative(ok).is_ok(), "{ok}");
    }
}

#[test]
fn paths_that_leave_the_root_are_refused() {
    use PathRefusal::*;
    for (raw, why) in [
        ("", Empty),
        ("   ", Empty),
        ("./.", Empty),
        ("a\0b", Nul),
        ("a\\b", Backslash),
        ("~/x", HomeRelative),
        ("/etc", Absolute),
        ("C:/x", DrivePrefix),
        ("./C:/x", DrivePrefix),
        ("..", Traversal),
        ("a/../../b", Traversal),
        ("a/.. /b", DotsOnly),
        ("a/..:x", DotsOnly),
        ("a/...", DotsOnly),
        (".git/config", GitDirectory),
        ("a/.GIT", GitDirectory),
        ("a/.git. /x", GitDirectory),
        (".git:stream", GitDirectory),
        ("GIT~1/hooks", GitDirectory),
    ] {
        assert_eq!(check_relative(raw).err(), Some(why), "{raw:?}");
    }
}

#[test]
fn a_managed_location_is_exactly_two_names_below_the_root() {
    let at = |root: &str, c: &'static str| managed_location(root.as_bytes(), c.as_bytes());
    let found = at("/data/worktrees", "/data/worktrees/goat/lane-1").expect("managed");
    assert_eq!(
        (found.repository, found.name),
        (&b"goat"[..], &b"lane-1"[..])
    );
    assert!(at("/data/worktrees/", "/data//worktrees/./goat/lane-1/").is_ok());
    for (root, candidate, why) in [
        (
            "/data/worktrees",
            "/data/worktrees",
            PathRefusal::WrongDepth,
        ),
        (
            "/data/worktrees",
            "/data/worktrees/goat",
            PathRefusal::WrongDepth,
        ),
        (
            "/data/worktrees",
            "/data/worktrees/goat/a/b",
            PathRefusal::WrongDepth,
        ),
        (
            "/data/worktrees",
            "/data/worktrees-old/goat/a",
            PathRefusal::OutsideRoot,
        ),
        ("/data/worktrees", "/data", PathRefusal::OutsideRoot),
        (
            "/data/worktrees",
            "/data/worktrees/goat/../x",
            PathRefusal::Traversal,
        ),
        ("/data/../x", "/x/a/b", PathRefusal::Traversal),
        ("/", "/a/b", PathRefusal::FilesystemRoot),
        ("data", "/data/a/b", PathRefusal::NotAbsolute),
        ("/data", "data/a/b", PathRefusal::NotAbsolute),
        ("/data", "/data/a/b\0", PathRefusal::Nul),
    ] {
        assert_eq!(at(root, candidate).err(), Some(why), "{root} {candidate}");
    }
}
