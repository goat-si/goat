//! Unit tests for `home_layout` Windows path matching, fallback error classification, case-
//! insensitive private-entry isolation, hard-link drift recovery, and junction repointing.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use super::overlay::materialize_overlay_with_ops;
use super::overlay_ops::{
    FallbackMode, LinkState, OverlayOps, is_hard_link_fallback_error, is_symlink_fallback_error,
    windows_paths_match,
};
use super::{HomeLayoutError, materialize_overlay_simulated};

#[test]
fn windows_path_matching_is_case_separator_and_trailing_slash_insensitive() {
    assert!(windows_paths_match(
        Path::new(r"C:\Users\Alice\.codex"),
        Path::new(r"c:\users\alice\.codex"),
    ));
    assert!(windows_paths_match(
        Path::new(r"C:\Users\Alice\.codex"),
        Path::new("C:/Users/Alice/.codex"),
    ));
    assert!(windows_paths_match(
        Path::new(r"\\?\C:\Users\Alice\.codex"),
        Path::new(r"C:\Users\Alice\.codex"),
    ));
    assert!(windows_paths_match(
        Path::new(r"C:\Users\Alice\.codex\sessions\"),
        Path::new(r"C:\Users\Alice\.codex\sessions"),
    ));
    assert!(windows_paths_match(Path::new(r"C:\"), Path::new(r"c:\")));
    assert!(!windows_paths_match(
        Path::new(r"C:\Users\Alice\.codex"),
        Path::new(r"C:\Users\Alice\.codex-2"),
    ));
}

#[test]
fn fallback_error_classifiers_gate_win32_raw_codes_by_os() {
    assert!(is_symlink_fallback_error(&io::Error::new(
        io::ErrorKind::PermissionDenied,
        "denied"
    )));
    assert!(is_symlink_fallback_error(&io::Error::new(
        io::ErrorKind::Unsupported,
        "unsupported"
    )));
    assert!(!is_symlink_fallback_error(&io::Error::new(
        io::ErrorKind::NotFound,
        "missing"
    )));
    assert!(is_hard_link_fallback_error(&io::Error::new(
        io::ErrorKind::CrossesDevices,
        "cross"
    )));
    assert!(!is_hard_link_fallback_error(&io::Error::new(
        io::ErrorKind::NotFound,
        "missing"
    )));
    // On Unix, raw OS error 17 is EEXIST and 5 is EIO — must NOT be misclassified as Windows fallback.
    #[cfg(unix)]
    {
        assert!(!is_hard_link_fallback_error(&io::Error::from_raw_os_error(
            17
        )));
        assert!(!is_symlink_fallback_error(&io::Error::from_raw_os_error(5)));
    }
    #[cfg(windows)]
    {
        assert!(is_symlink_fallback_error(&io::Error::from_raw_os_error(
            1314
        )));
        assert!(is_hard_link_fallback_error(&io::Error::from_raw_os_error(
            17
        )));
        assert!(is_hard_link_fallback_error(&io::Error::from_raw_os_error(
            1142
        )));
    }
}

/// A network folder takes no junction, so without the right to make symbolic links nothing can link
/// it. The message says so, names no path and does not send the person to reinstall Codex.
#[cfg(windows)]
#[test]
fn a_shared_folder_windows_cannot_link_says_why() {
    use super::overlay_ops::{WindowsOps, create_junction};
    const PRIVILEGE_NOT_HELD: i32 = 1314;

    struct NetworkHome;
    impl OverlayOps for NetworkHome {
        fn allow_fallback(&self) -> bool {
            true
        }
        fn case_insensitive(&self) -> bool {
            true
        }
        fn create_dir_link(&self, _target: &Path, link: &Path) -> io::Result<()> {
            let refused = io::Error::from_raw_os_error(PRIVILEGE_NOT_HELD);
            create_junction(Path::new(r"\\server\share\.codex\sessions"), link, refused)
        }
        fn create_file_symlink(&self, target: &Path, link: &Path) -> io::Result<()> {
            WindowsOps.create_file_symlink(target, link)
        }
        fn create_hard_link(&self, target: &Path, link: &Path) -> io::Result<()> {
            WindowsOps.create_hard_link(target, link)
        }
        fn link_state(&self, path: &Path) -> Result<LinkState, HomeLayoutError> {
            WindowsOps.link_state(path)
        }
        fn remove_link(&self, link: &Path, state: &LinkState) -> io::Result<()> {
            WindowsOps.remove_link(link, state)
        }
        fn paths_match(&self, a: &Path, b: &Path) -> bool {
            WindowsOps.paths_match(a, b)
        }
    }

    let root = tempfile::tempdir().unwrap();
    let (shared, second) = (root.path().join("shared"), root.path().join("second"));
    let error = materialize_overlay_with_ops(&shared, &second, &NetworkHome).unwrap_err();
    assert!(matches!(
        &error,
        HomeLayoutError::DirectoryLinkRefused { entry, source, .. }
            if entry == "sessions" && source.raw_os_error() == Some(PRIVILEGE_NOT_HELD)
    ));
    let said = error.to_string();
    for part in [
        "'sessions'",
        "os error 1314",
        "local NTFS drive",
        "Developer Mode",
    ] {
        assert!(said.contains(part), "{part}: {said}");
    }
    assert!(!said.contains("server") && !said.to_lowercase().contains("install"));
    assert!(!said.contains(&*root.path().to_string_lossy()));
    // No half-made link or temporary folder stays behind.
    assert_eq!(std::fs::read_dir(&second).unwrap().count(), 0);
}

/// A person's own database folder wins. Without one, a second account on Windows opens the shared
/// databases by their own names. Elsewhere SQLite follows the links, and nothing is set.
#[test]
fn a_second_account_opens_the_shared_databases_where_they_are() {
    let root = std::env::temp_dir();
    let (shared, second) = (root.join("shared"), root.join("second"));
    let env_of = |layout: &super::HomeLayout, given: &[(&str, &str)]| {
        let mut env: Vec<(std::ffi::OsString, std::ffi::OsString)> =
            given.iter().map(|(k, v)| (k.into(), v.into())).collect();
        layout.push_env(&mut env);
        let last = |name: &str| {
            let found = env.iter().rev().find(|(key, _)| key == name);
            found.map(|(_, value)| PathBuf::from(value))
        };
        (last("CODEX_HOME"), last("CODEX_SQLITE_HOME"))
    };
    let overlay = super::resolve(Some(&shared), Some(&second), &root);
    let given = [("CODEX_SQLITE_HOME", "chosen")];
    assert_eq!(
        env_of(&overlay, &given),
        (Some(second.clone()), Some("chosen".into()))
    );
    if std::env::var_os("CODEX_SQLITE_HOME").is_none() {
        let expected = cfg!(windows).then(|| shared.clone());
        assert_eq!(env_of(&overlay, &[]), (Some(second), expected));
    }
    let direct = super::resolve(Some(&shared), None, &root);
    assert_eq!(env_of(&direct, &[]), (Some(shared), None));
}

#[test]
fn junction_and_reparse_states_repoint_and_refuse_auth_reparse() {
    struct MockJunctionOps {
        junction_target: Mutex<PathBuf>,
        reparse_auth: bool,
        created_dirs: Mutex<Vec<PathBuf>>,
    }

    impl OverlayOps for MockJunctionOps {
        fn allow_fallback(&self) -> bool {
            true
        }
        fn case_insensitive(&self) -> bool {
            true
        }
        fn create_dir_link(&self, target: &Path, link: &Path) -> io::Result<()> {
            self.created_dirs.lock().unwrap().push(link.to_path_buf());
            if link.file_name().and_then(|n| n.to_str()) == Some("sessions") {
                *self.junction_target.lock().unwrap() = target.to_path_buf();
            }
            Ok(())
        }
        fn create_file_symlink(&self, _target: &Path, _link: &Path) -> io::Result<()> {
            Err(io::Error::new(io::ErrorKind::PermissionDenied, "denied"))
        }
        fn create_hard_link(&self, target: &Path, link: &Path) -> io::Result<()> {
            std::fs::hard_link(target, link)
        }
        fn link_state(&self, path: &Path) -> Result<LinkState, HomeLayoutError> {
            match path.file_name().and_then(|n| n.to_str()) {
                Some("sessions") => Ok(LinkState::Junction(
                    self.junction_target.lock().unwrap().clone(),
                )),
                Some("auth.json") if self.reparse_auth => Ok(LinkState::OtherReparsePoint),
                _ => Ok(LinkState::Missing),
            }
        }
        fn remove_link(&self, _link: &Path, _state: &LinkState) -> io::Result<()> {
            Ok(())
        }
        fn paths_match(&self, a: &Path, b: &Path) -> bool {
            a == b
        }
    }

    let base =
        std::env::temp_dir().join(format!("goat2-codex-overlay-mock-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let shared = base.join("shared");
    let effective = base.join("effective");

    let ops = MockJunctionOps {
        junction_target: Mutex::new(base.join("stale-target")),
        reparse_auth: false,
        created_dirs: Mutex::new(Vec::new()),
    };
    materialize_overlay_with_ops(&shared, &effective, &ops).unwrap();
    assert_eq!(
        *ops.junction_target.lock().unwrap(),
        shared.join("sessions")
    );
    assert!(
        ops.created_dirs
            .lock()
            .unwrap()
            .contains(&effective.join("sessions"))
    );

    let bad_auth = MockJunctionOps {
        junction_target: Mutex::new(shared.join("sessions")),
        reparse_auth: true,
        created_dirs: Mutex::new(Vec::new()),
    };
    assert!(matches!(
        materialize_overlay_with_ops(&shared, &effective, &bad_auth),
        Err(HomeLayoutError::PrivateEntrySymlink { entry, .. }) if entry == "auth.json"
    ));

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn case_insensitive_fallback_blocks_mixed_case_private_files_and_handles_hardlink_inplace_drift() {
    let base = std::env::temp_dir().join(format!("goat2-codex-overlay-ci-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let shared = base.join("shared");
    let effective = base.join("effective");
    std::fs::create_dir_all(&shared).unwrap();
    std::fs::write(shared.join("Auth.json"), "{\"primary\": 1}").unwrap();
    std::fs::write(shared.join("Models_Cache.json"), "{}").unwrap();
    std::fs::write(shared.join("Auth.lock"), "l").unwrap();
    std::fs::write(shared.join("Auth.json.lock"), "l2").unwrap();
    std::fs::write(shared.join("config.toml"), "v1").unwrap();

    // Even in copy-only fallback, mixed-case private entries are NEVER copied or linked.
    materialize_overlay_simulated(&shared, &effective, FallbackMode::NoSymlinksCopyOnly).unwrap();
    for forbidden in [
        "Auth.json",
        "Models_Cache.json",
        "Auth.lock",
        "Auth.json.lock",
    ] {
        assert!(
            std::fs::symlink_metadata(effective.join(forbidden)).is_err(),
            "{forbidden} must never be copied across accounts"
        );
    }

    // Hard-link in-place shared edit followed by atomic rewrite of shared/config.toml must
    // re-link cleanly instead of freezing as Detached.
    let eff_hl = base.join("effective-hl");
    materialize_overlay_simulated(&shared, &eff_hl, FallbackMode::NoSymlinksHardLink).unwrap();
    assert!(
        goat2_engine_api::private_fs::same_file_identity(
            &shared.join("config.toml"),
            &eff_hl.join("config.toml")
        )
        .unwrap()
    );
    // In-place edit on the shared inode (both see v2).
    std::fs::write(shared.join("config.toml"), "v2-inplace").unwrap();
    // Atomic replacement on shared (breaks hard link; shared has v3, eff_hl still has v2-inplace).
    let tmp = shared.join("config.tmp");
    std::fs::write(&tmp, "v3-atomic").unwrap();
    std::fs::rename(&tmp, shared.join("config.toml")).unwrap();

    materialize_overlay_simulated(&shared, &eff_hl, FallbackMode::NoSymlinksHardLink).unwrap();
    assert!(
        goat2_engine_api::private_fs::same_file_identity(
            &shared.join("config.toml"),
            &eff_hl.join("config.toml")
        )
        .unwrap(),
        "broken hard link after in-place + atomic shared edit must re-link"
    );
    assert_eq!(
        std::fs::read_to_string(eff_hl.join("config.toml")).unwrap(),
        "v3-atomic"
    );

    // Deleting a hard-linked file from shared after in-place edits cleans up effective cleanly so
    // recreating it later does not trigger EntryConflict.
    std::fs::write(shared.join("config.toml"), "v4-inplace").unwrap();
    std::fs::remove_file(shared.join("config.toml")).unwrap();
    materialize_overlay_simulated(&shared, &eff_hl, FallbackMode::NoSymlinksHardLink).unwrap();
    assert!(std::fs::symlink_metadata(eff_hl.join("config.toml")).is_err());

    std::fs::write(shared.join("config.toml"), "v5-recreated").unwrap();
    materialize_overlay_simulated(&shared, &eff_hl, FallbackMode::NoSymlinksHardLink).unwrap();
    assert_eq!(
        std::fs::read_to_string(eff_hl.join("config.toml")).unwrap(),
        "v5-recreated"
    );

    let _ = std::fs::remove_dir_all(&base);
}
