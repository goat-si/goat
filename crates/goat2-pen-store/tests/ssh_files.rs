//! Which node keeps its ssh files in the user's ~/.ssh (pen/internal/state/sshfiles_test.go's cases).

use std::path::Path;

use goat2_pen_store::dirs::{
    ChannelTag, default_dir_in, is_temporary, own_ssh_dir, product, uses_user_ssh_dir,
};

const CHANNELS: [ChannelTag; 2] = [ChannelTag::Release, ChannelTag::Dev];

/// A home that is in no temporary folder: it need not exist.
fn owner() -> std::path::PathBuf {
    if cfg!(windows) {
        r"C:\home\owner".into()
    } else {
        "/home/owner".into()
    }
}

#[test]
fn only_the_default_node_uses_the_users_ssh_folder() {
    let root = tempfile::tempdir().unwrap();
    let home = owner();
    for ch in CHANNELS {
        let users = |d: &Path| uses_user_ssh_dir(ch, d, Some(&home));
        let folder = format!(".{}", product(ch));
        assert!(users(&default_dir_in(ch, &home)));
        assert!(users(&home.join("x").join("..").join(&folder).join("pen")));
        for d in [
            root.path().join("pen"),
            root.path().join(&folder).join("pen"),
            home.join("scratch").join("pen"),
            home.join(&folder).join("pen").join("inner"),
            home.join(&folder),
        ] {
            assert!(!users(&d), "{}", d.display());
        }
        assert!(!uses_user_ssh_dir(ch, &default_dir_in(ch, &home), None));
    }
    assert_eq!(own_ssh_dir(&home), home.join("ssh"));
}

#[test]
fn a_node_inside_a_scratch_home_uses_that_homes_ssh_folder() {
    let (home, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    for ch in CHANNELS {
        assert!(uses_user_ssh_dir(
            ch,
            &home.path().join(".pen"),
            Some(home.path())
        ));
        assert!(!uses_user_ssh_dir(
            ch,
            &other.path().join("pen"),
            Some(home.path())
        ));
    }
}

#[cfg(unix)]
#[test]
fn the_default_node_is_found_through_a_symlink() {
    let (home, disk) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    for ch in CHANNELS {
        std::os::unix::fs::symlink(disk.path(), home.path().join(format!(".{}", product(ch))))
            .unwrap();
        assert!(uses_user_ssh_dir(
            ch,
            &disk.path().join("pen"),
            Some(home.path())
        ));
    }
}

#[test]
fn temporary_folders() {
    let root = tempfile::tempdir().unwrap();
    assert!(is_temporary(&root.path().join("a").join("b")));
    assert!(!is_temporary(&std::env::temp_dir()));
    assert!(!is_temporary(&owner()));
}
