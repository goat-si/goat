use std::ffi::OsStr;
#[cfg(unix)]
use std::path::Path;

use super::*;

#[test]
fn windows_names_with_a_meaning_of_their_own_are_not_plain() {
    for name in ["a.txt", ".goat2", "데이터", "a b"] {
        assert!(is_plain_name(OsStr::new(name), true), "{name}");
    }
    for name in ["a:stream", "a.", "a ", "a\\b", "a?", "a\u{1}"] {
        assert!(!is_plain_name(OsStr::new(name), true), "{name}");
        assert!(is_plain_name(OsStr::new(name), false), "{name}");
    }
    assert!(!is_plain_name(OsStr::new(""), false));
}

#[cfg(unix)]
fn hold(path: &Path) -> HeldFolder {
    let mut folder = HeldFolder::top_of(path).unwrap();
    for name in plain_names(path.strip_prefix("/").unwrap()).unwrap() {
        folder = folder.child(&name).unwrap();
    }
    folder
}

/// What file systems without a rename that keeps an existing file use.
#[cfg(unix)]
#[test]
fn a_reserved_name_is_never_taken_from_another_file() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().canonicalize().unwrap();
    let folder = hold(&path);
    let [staged, free, taken] = ["staged", "free", "taken"].map(OsStr::new);
    std::fs::write(path.join(staged), "new").unwrap();
    std::fs::write(path.join(taken), "old").unwrap();
    let err = folder.publish_by_reserving(staged, taken).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
    assert_eq!(std::fs::read_to_string(path.join(taken)).unwrap(), "old");
    // The reserved name is given back when the file to publish is gone.
    assert!(
        folder
            .publish_by_reserving(OsStr::new("gone"), free)
            .is_err()
    );
    assert!(!path.join(free).exists());
    folder.publish_by_reserving(staged, free).unwrap();
    assert_eq!(std::fs::read_to_string(path.join(free)).unwrap(), "new");
    assert!(!path.join(staged).exists());
}

#[cfg(unix)]
#[test]
fn the_levels_of_a_folder_end_at_the_top() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().canonicalize().unwrap();
    let levels = hold(&path).levels().unwrap();
    let by_path: Vec<PlaceId> = path.ancestors().map(|p| PlaceId::of(p).unwrap()).collect();
    assert_eq!(levels, by_path);
    assert_eq!(hold(Path::new("/")).levels().unwrap().len(), 1);
}

/// Asked of the open folder alone, so that it also holds when the file system is mounted elsewhere.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn file_systems_of_open_files_and_processes_are_recognised_by_their_type() {
    let temp = tempfile::tempdir().unwrap();
    let ordinary = temp.path().canonicalize().unwrap();
    std::fs::write(ordinary.join("a"), "a").unwrap();
    let system: &[&str] = if cfg!(target_os = "macos") {
        &["/dev", "/dev/fd"]
    } else {
        &["/proc", "/proc/sys"]
    };
    for path in system {
        assert!(
            hold(Path::new(path)).is_on_system_files().unwrap(),
            "{path}"
        );
    }
    for path in [Path::new("/"), &ordinary] {
        assert!(!hold(path).is_on_system_files().unwrap());
    }
    let file = hold(&ordinary).open_file(OsStr::new("a")).unwrap();
    assert!(!is_on_system_files(&file).unwrap());
}

#[cfg(unix)]
#[test]
fn removing_and_moving_follow_no_link() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().canonicalize().unwrap();
    let [closed, open] = ["closed", "open"].map(|name| path.join(name));
    std::fs::create_dir_all(open.join("tree/deep")).unwrap();
    std::fs::create_dir(&closed).unwrap();
    std::fs::write(closed.join("kept"), "kept").unwrap();
    std::fs::write(open.join("tree/deep/file"), "x").unwrap();
    std::os::unix::fs::symlink(&closed, open.join("tree/deep/link")).unwrap();
    std::os::unix::fs::symlink(&closed, open.join("way")).unwrap();
    let folder = HeldFolder::at(&open).unwrap();
    folder.remove_all(OsStr::new("tree")).unwrap();
    folder.remove_all(OsStr::new("never there")).unwrap();
    assert!(!open.join("tree").exists());
    // The path leads elsewhere now, and the held folder is still the old one.
    std::fs::rename(&open, path.join("moved")).unwrap();
    std::os::unix::fs::symlink(&closed, &open).unwrap();
    folder.remove_all(OsStr::new("kept")).unwrap();
    std::fs::write(path.join("new"), "new").unwrap();
    let source = HeldFolder::at(&path).unwrap();
    let [new, kept] = ["new", "kept"].map(OsStr::new);
    folder.copy_from(&source, new, kept).unwrap();
    assert!(folder.copy_from(&source, new, kept).is_err());
    folder.take(&source, new, kept).unwrap();
    assert!(!path.join("new").exists());
    assert_eq!(
        std::fs::read_to_string(path.join("moved/kept")).unwrap(),
        "new"
    );
    assert_eq!(
        std::fs::read_to_string(closed.join("kept")).unwrap(),
        "kept"
    );
}
