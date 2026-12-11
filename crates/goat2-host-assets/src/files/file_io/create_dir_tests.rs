//! Tests for the two New folder actions (file_io/create_dir.rs).

use super::*;

fn workspace() -> (tempfile::TempDir, PathBuf, String) {
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap().join("ws");
    fs::create_dir(&root).unwrap();
    let cwd = root.to_str().unwrap().to_owned();
    (dir, root, cwd)
}

#[test]
fn folder_names_are_one_plain_segment_and_windows_adds_its_own_rules() {
    for name in [
        "src",
        "my app",
        "a.b",
        "한글 폴더",
        "x-1_2",
        ".config",
        "~tilde",
    ] {
        assert!(valid_folder_name_on(name, false), "{name}");
    }
    for name in [
        "",
        ".",
        "..",
        "a/b",
        "a\\b",
        " lead",
        "trail ",
        "tab\tin",
        "nul\0",
        "new\nline",
        ".git",
        ".GIT",
        ".git.",
        "GIT~1",
        ".git:stream",
    ] {
        assert!(!valid_folder_name_on(name, false), "{name:?}");
        assert!(!valid_folder_name_on(name, true), "{name:?} on Windows");
    }
    assert!(!valid_folder_name_on(&"a".repeat(256), false));
    assert!(valid_folder_name_on(&"a".repeat(255), false));
    for name in [
        "CON", "nul.txt", "a:b", "q?", "star*", "pipe|", "lt<", "gt>", "quote\"", "dot.",
    ] {
        assert!(
            valid_folder_name_on(name, false),
            "{name} is ordinary off Windows"
        );
        assert!(!valid_folder_name_on(name, true), "{name} on Windows");
    }
}

#[test]
fn a_workspace_folder_is_made_with_missing_parents_and_reported_relative() {
    let (_dir, root, cwd) = workspace();
    let made = create_directory(&cwd, "notes", None).unwrap();
    assert_eq!(made.relative_path, "notes");
    assert!(root.join("notes").is_dir());
    let nested = create_directory(&cwd, "./a/b/c/", None).unwrap();
    assert_eq!(nested.relative_path, "a/b/c");
    assert!(root.join("a/b/c").is_dir());
    // Inside an existing folder.
    assert_eq!(
        create_directory(&cwd, "notes/2026", None)
            .unwrap()
            .relative_path,
        "notes/2026"
    );
}

#[test]
fn a_taken_name_is_never_replaced() {
    let (_dir, root, cwd) = workspace();
    fs::create_dir(root.join("there")).unwrap();
    fs::write(root.join("file.txt"), "keep").unwrap();
    assert_eq!(
        create_directory(&cwd, "there", None).unwrap_err(),
        FileFailure::AlreadyExists
    );
    assert_eq!(
        create_directory(&cwd, "file.txt", None).unwrap_err(),
        FileFailure::AlreadyExists
    );
    assert_eq!(fs::read_to_string(root.join("file.txt")).unwrap(), "keep");
    // A file on the way is not a folder to go through.
    assert_eq!(
        create_directory(&cwd, "file.txt/inner", None).unwrap_err(),
        FileFailure::AlreadyExists
    );
    let error = FileFailure::AlreadyExists.to_command_error();
    assert_eq!(
        (error.reason.as_str(), error.code),
        ("already_exists", AgentSurfaceErrorCode::Conflict)
    );
}

#[test]
fn names_that_leave_the_workspace_or_reach_git_are_refused_and_nothing_is_made() {
    let (dir, root, cwd) = workspace();
    let outside = dir.path().join("outside");
    for (requested, failure) in [
        ("../outside", FileFailure::InvalidName),
        ("a/../../outside", FileFailure::InvalidName),
        ("", FileFailure::InvalidName),
        (".", FileFailure::InvalidName),
        ("./", FileFailure::InvalidName),
        (".git", FileFailure::InvalidName),
        ("sub/.git/hooks", FileFailure::InvalidName),
        ("sub/.GIT./x", FileFailure::InvalidName),
        ("bad\u{7}name", FileFailure::InvalidName),
        (" padded", FileFailure::InvalidName),
        ("/abs/olute", FileFailure::WorkspacePathOutsideRoot),
        ("~/home", FileFailure::WorkspacePathOutsideRoot),
        ("C:/drive", FileFailure::WorkspacePathOutsideRoot),
        ("\\\\server\\share", FileFailure::WorkspacePathOutsideRoot),
    ] {
        assert_eq!(
            create_directory(&cwd, requested, None).unwrap_err(),
            failure,
            "{requested:?}"
        );
    }
    assert!(!outside.exists());
    assert!(
        !root.join("sub").exists(),
        "a refused path makes nothing on the way"
    );
    let message = FileFailure::InvalidName.to_command_error().message;
    assert!(!message.contains(&cwd));
}

#[cfg(unix)]
#[test]
fn a_link_out_of_the_workspace_is_not_followed() {
    let (dir, root, cwd) = workspace();
    let outside = dir.path().join("elsewhere");
    fs::create_dir(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, root.join("out")).unwrap();
    std::os::unix::fs::symlink(dir.path().join("missing"), root.join("dangling")).unwrap();
    assert_eq!(
        create_directory(&cwd, "out/new", None).unwrap_err(),
        FileFailure::ResolvedPathOutsideRoot
    );
    assert!(!outside.join("new").exists());
    assert!(create_directory(&cwd, "dangling", None).is_err());
    assert!(create_directory(&cwd, "dangling/x", None).is_err());
    assert!(!dir.path().join("missing").exists());
    // A link that stays inside the workspace is a folder like any other.
    fs::create_dir(root.join("real")).unwrap();
    std::os::unix::fs::symlink(root.join("real"), root.join("alias")).unwrap();
    assert_eq!(
        create_directory(&cwd, "alias/kid", None)
            .unwrap()
            .relative_path,
        "alias/kid"
    );
    assert!(root.join("real/kid").is_dir());
}

#[test]
fn the_hosts_data_folder_is_refused_except_inside_a_managed_worktree() {
    let (_dir, root, cwd) = workspace();
    let data = root.join("goat-data");
    fs::create_dir_all(data.join("worktrees/wt")).unwrap();
    for requested in [
        "goat-data/new",
        "goat-data/worktrees/new",
        "goat-data/threads/x",
    ] {
        assert_eq!(
            create_directory(&cwd, requested, Some(&data)).unwrap_err(),
            FileFailure::ResolvedPathOutsideRoot,
            "{requested}"
        );
    }
    assert!(!data.join("new").exists() && !data.join("threads").exists());
    assert!(!data.join("worktrees/new").exists());
    create_directory(&cwd, "goat-data/worktrees/wt/src", Some(&data)).unwrap();
    assert!(data.join("worktrees/wt/src").is_dir());
}

#[test]
fn windows_rules_apply_per_segment_on_a_windows_host() {
    let (_dir, root, cwd) = workspace();
    for requested in ["CON", "a/nul.txt", "ab:c", "dot.", "a\\..\\..\\b"] {
        assert_eq!(
            create_directory_on(&cwd, requested, None, true).unwrap_err(),
            FileFailure::InvalidName,
            "{requested}"
        );
    }
    assert!(!root.join("a").exists());
    // A drive-relative name is not inside the workspace.
    assert_eq!(
        create_directory_on(&cwd, "x:y", None, true).unwrap_err(),
        FileFailure::WorkspacePathOutsideRoot
    );
}

// Add project's New folder.

#[test]
fn a_browsed_folder_gets_a_new_child_answered_by_name_and_full_path() {
    let (_dir, root, cwd) = workspace();
    let made = create_browsed_directory(&cwd, "my-app", None).unwrap();
    assert_eq!(made.name, "my-app");
    assert_eq!(made.full_path, root.join("my-app").to_str().unwrap());
    assert!(root.join("my-app").is_dir());
    let trailing = create_browsed_directory(&format!("{cwd}/"), "second", None).unwrap();
    assert_eq!(trailing.full_path, root.join("second").to_str().unwrap());
}

#[cfg(unix)]
#[test]
fn a_browsed_parent_reached_through_a_link_keeps_its_name() {
    let (dir, root, _cwd) = workspace();
    std::os::unix::fs::symlink(&root, dir.path().join("link")).unwrap();
    let shown = dir.path().join("link");
    let made = create_browsed_directory(shown.to_str().unwrap(), "kid", None).unwrap();
    assert_eq!(made.full_path, shown.join("kid").to_str().unwrap());
    assert!(root.join("kid").is_dir());
}

#[test]
fn a_browsed_create_refuses_without_echoing_the_path() {
    let (_dir, root, cwd) = workspace();
    fs::create_dir(root.join("taken")).unwrap();
    fs::write(root.join("plain.txt"), "x").unwrap();
    fs::create_dir_all(root.join("repo/.git/objects")).unwrap();
    let cases = [
        (cwd.clone(), "taken", CreateDirectoryError::AlreadyExists),
        (cwd.clone(), "a/b", CreateDirectoryError::InvalidName),
        (cwd.clone(), "..", CreateDirectoryError::InvalidName),
        (cwd.clone(), ".git", CreateDirectoryError::InvalidName),
        (cwd.clone(), " x", CreateDirectoryError::InvalidName),
        (
            format!("{cwd}/nope"),
            "x",
            CreateDirectoryError::ParentMissing,
        ),
        (
            format!("{cwd}/plain.txt"),
            "x",
            CreateDirectoryError::ParentNotDirectory,
        ),
        (
            format!("{cwd}/repo/.git"),
            "x",
            CreateDirectoryError::ProtectedLocation,
        ),
        (
            format!("{cwd}/repo/.git/objects"),
            "x",
            CreateDirectoryError::ProtectedLocation,
        ),
        (
            "relative/here".to_owned(),
            "x",
            CreateDirectoryError::ParentNotAbsolute,
        ),
    ];
    for (parent, name, expected) in cases {
        let error = create_browsed_directory(&parent, name, None).unwrap_err();
        assert_eq!(error, expected, "{parent} {name}");
        let wire = error.to_command_error();
        assert_eq!(wire.reason, expected.reason());
        assert!(!wire.message.contains(&cwd), "{}", wire.message);
    }
    assert!(!root.join("nope").exists());
    assert!(!root.join("repo/.git/x").exists());
    #[cfg(not(windows))]
    assert_eq!(
        create_browsed_directory("C:\\Users", "x", None).unwrap_err(),
        CreateDirectoryError::WindowsPathUnsupported
    );
    assert_eq!(
        create_browsed_directory_on(&cwd, "CON", None, true).unwrap_err(),
        CreateDirectoryError::InvalidName
    );
}

#[test]
fn a_browsed_create_stays_out_of_the_hosts_data_folder_but_not_its_worktrees() {
    let (_dir, root, cwd) = workspace();
    let data = root.join("goat-data");
    fs::create_dir_all(data.join("worktrees/wt")).unwrap();
    fs::create_dir_all(data.join("threads")).unwrap();
    for parent in [data.clone(), data.join("worktrees"), data.join("threads")] {
        assert_eq!(
            create_browsed_directory(parent.to_str().unwrap(), "x", Some(&data)).unwrap_err(),
            CreateDirectoryError::ProtectedLocation,
            "{}",
            parent.display()
        );
        assert!(!parent.join("x").exists());
    }
    let wt = data.join("worktrees/wt");
    create_browsed_directory(wt.to_str().unwrap(), "src", Some(&data)).unwrap();
    assert!(wt.join("src").is_dir());
    // Next to the data folder is an ordinary place.
    create_browsed_directory(&cwd, "beside", Some(&data)).unwrap();
}

#[cfg(unix)]
#[test]
fn a_browsed_parent_the_host_may_not_write_says_so() {
    use std::os::unix::fs::PermissionsExt;
    let (_dir, root, _cwd) = workspace();
    let locked = root.join("locked");
    fs::create_dir(&locked).unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
    let writable = fs::create_dir(locked.join("probe")).is_ok(); // root writes anyway
    let result = create_browsed_directory(locked.to_str().unwrap(), "x", None);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    if !writable {
        assert_eq!(result.unwrap_err(), CreateDirectoryError::PermissionDenied);
    }
}
