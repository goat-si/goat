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
    assert!(!is_temporary(&owner()));
}

/// Only what is inside a temporary folder counts, not that folder. A TMPDIR nested in a usual one (CI's /tmp/t, macOS's
/// /var/folders/x/T) is inside that one. This test runs itself again per TMPDIR: the variable is the whole process's.
#[cfg(unix)]
#[test]
fn a_temporary_folder_is_not_inside_itself_but_a_nested_one_is_inside_its_parent() {
    const PROBE: &str = "GOAT2_TEST_TEMPORARY_PROBE";
    if let Ok(case) = std::env::var(PROBE) {
        let (dir, want) = case.split_once('=').unwrap();
        assert_eq!(is_temporary(Path::new(dir)).to_string(), want, "{dir}");
        return;
    }
    for (tmpdir, case) in [
        ("/tmp", "/tmp=false"),
        ("/tmp", "/tmp/t=true"),
        ("/tmp/t", "/tmp=false"),
        ("/tmp/t", "/tmp/t=true"),
        ("/tmp/t", "/tmp/other=true"),
        ("/home/owner", "/home/owner=false"),
        ("/home/owner", "/home/owner/pen=true"),
        ("/home/owner/tmp", "/home/owner=false"),
        ("/", "/home/owner=false"),
    ] {
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "a_temporary_folder_is_not_inside_itself_but_a_nested_one_is_inside_its_parent",
            ])
            .env(PROBE, case)
            .env("TMPDIR", tmpdir)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "TMPDIR={tmpdir} {case}: {}",
            String::from_utf8_lossy(&out.stdout)
        );
    }
}
