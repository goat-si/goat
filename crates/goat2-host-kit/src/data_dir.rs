//! The data dir (moved from goat2-host `server.rs` with R-FP-5).

use std::path::{Path, PathBuf};

/// Secure the configured data directory and return the path for opening its files.
pub fn prepare_data_dir_for_storage(data_dir: &Path) -> std::io::Result<PathBuf> {
    prepare_data_dir(data_dir)?;
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;

        const MAX_PATH: usize = 260;
        // Leave room for nested SQLite filenames, including their journal suffixes and the
        // terminating NUL. File APIs used by Rust handle long paths, but SQLite takes names.
        const STORAGE_PATH_HEADROOM: usize = 64;
        if data_dir.as_os_str().encode_wide().count() >= MAX_PATH - STORAGE_PATH_HEADROOM {
            return data_dir.canonicalize();
        }
    }
    Ok(data_dir.to_path_buf())
}

/// Create the data dir private to this user, or make an existing one of this user's safe to
/// hold host.json (P5-N on lidge: under Ubuntu's default umask 0002, create_dir_all gave 0775 and
/// the host.json check refused a first start).
///
/// Unix: a missing data dir is created with mode 0700, and so is every missing folder above it
/// (DirBuilder applies the mode to each folder it creates). An existing data dir owned by this
/// user loses only its group/other write bits; read bits stay as the person set them. Nothing
/// is changed on a data dir owned by another account, nor on any folder above the data dir:
/// the host.json check then refuses as before.
///
/// Windows (R-FP-5): a missing data dir is created with the owner-only DACL (owner = this user,
/// one protected entry for this user, inherited by what is created inside), since a mode secures
/// nothing there. An existing data dir that an account other than this user, SYSTEM and
/// Administrators may change (owner_acl's foreign_writer rule, as Unix drops group/other write)
/// is made owner-only, so nobody else can rename or replace what it holds (the private folders and
/// files the secrets, Grok and Cursor stores keep inside it). Either failing fails the start.
pub fn prepare_data_dir(data_dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(data_dir)?;
        let meta = std::fs::metadata(data_dir)?;
        // SAFETY: geteuid has no preconditions.
        let me = unsafe { libc::geteuid() };
        if meta.uid() == me && meta.mode() & 0o022 != 0 {
            tracing::warn!("the data dir was writable by other users; that access was removed");
            std::fs::set_permissions(
                data_dir,
                std::fs::Permissions::from_mode(meta.mode() & 0o7777 & !0o022),
            )?;
        }
    }
    #[cfg(not(unix))]
    match std::fs::symlink_metadata(data_dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            goat2_engine_api::private_fs::create_private_dir_all(data_dir)?;
        }
        Err(e) => return Err(e),
        Ok(_) => {
            #[cfg(windows)]
            {
                use goat2_engine_api::owner_acl::{Kind, Pinned};
                // A data dir reached through a junction or symlink (a moved data dir) is checked
                // where it lives.
                let real = std::fs::canonicalize(data_dir)?;
                let writer = Pinned::open_readonly(&real, Kind::Dir)?.foreign_writer()?;
                if writer.is_some() {
                    tracing::warn!(
                        "the data dir could be changed by other accounts; it is now this user's alone"
                    );
                    Pinned::open(&real, Kind::Dir)?.make_exact()?;
                }
            }
            #[cfg(not(windows))]
            std::fs::create_dir_all(data_dir)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R-FP-5: a new data dir (and the missing folders above it) is this user's alone on every
    /// platform (the DACL on Windows, where a mode secures nothing).
    #[test]
    fn a_new_data_dir_is_private() {
        use goat2_engine_api::private_fs::is_private;
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("new").join("data");
        prepare_data_dir(&data).unwrap();
        assert!(is_private(&data).unwrap());
    }

    /// R-FP-5: an existing Windows data dir another account may change (here Everyone may modify
    /// it) is made this user's alone, so nobody else can swap the private folders inside it.
    #[cfg(windows)]
    #[test]
    fn an_existing_data_dir_others_may_change_is_made_private_on_windows() {
        use goat2_engine_api::owner_acl::{Kind, Pinned};
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        std::fs::create_dir(&data).unwrap();
        assert!(
            std::process::Command::new("icacls")
                .arg(&data)
                .args(["/grant", "*S-1-1-0:(OI)(CI)M"])
                .output()
                .unwrap()
                .status
                .success()
        );
        let writer = || {
            Pinned::open_readonly(&data, Kind::Dir)
                .unwrap()
                .foreign_writer()
                .unwrap()
        };
        assert!(writer().is_some());
        prepare_data_dir(&data).unwrap();
        assert_eq!(writer(), None);
        assert!(goat2_engine_api::private_fs::is_private(&data).unwrap());
    }

    /// The same for an existing data dir this user owns but holds no WRITE_OWNER on (a folder a
    /// sandbox account made in a temp folder that grants it Modify only): the start keeps the
    /// owner and makes the DACL this user's alone, instead of failing with access denied.
    #[cfg(windows)]
    #[test]
    fn an_owned_data_dir_without_write_owner_is_made_private_on_windows() {
        use goat2_engine_api::owner_acl::{Kind, Pinned, current_user_sid};
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        std::fs::create_dir(&data).unwrap();
        let me = current_user_sid().unwrap();
        assert!(
            std::process::Command::new("icacls")
                .arg(&data)
                .args(["/inheritance:r", "/grant:r"])
                .arg(format!("*{me}:(OI)(CI)M"))
                .args(["/grant", "*S-1-1-0:(OI)(CI)M"])
                .output()
                .unwrap()
                .status
                .success()
        );
        let writer = || {
            Pinned::open_readonly(&data, Kind::Dir)
                .unwrap()
                .foreign_writer()
                .unwrap()
        };
        assert!(writer().is_some());
        prepare_data_dir(&data).unwrap();
        assert_eq!(writer(), None);
        assert!(goat2_engine_api::private_fs::is_private(&data).unwrap());
    }
}
