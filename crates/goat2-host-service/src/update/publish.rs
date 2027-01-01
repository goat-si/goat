//! Publishing a staged version and switching the install prefix launchers to it.
use super::*;

/// Publish the staged version without replacing an existing directory.
pub fn publish_version(stage: &Stage, versions: &Path, version: &str) -> Result<PathBuf, String> {
    if !valid_version(version) {
        return Err("invalid version".into());
    }
    let source = stage.root.join("version");
    let target = versions.join(version);
    match rename_noreplace(&source, &target) {
        Ok(()) => Ok(target),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            let metadata = fs::symlink_metadata(&target).map_err(|e| e.to_string())?;
            if !metadata.is_dir() || metadata.file_type().is_symlink() {
                return Err("existing version is not a directory".into());
            }
            // A Linux or Windows server version is compared whole (install-goat2-server.sh
            // `diff -r`): a changed, missing or extra file anywhere, helper node_modules included,
            // means the installed version is not this archive.
            if required_entries_here().is_some() {
                if let Some(path) = server_archive::first_difference(&source, &target)? {
                    return Err(format!(
                        "version {version} already exists with different contents ({})",
                        path.display()
                    ));
                }
                return Ok(target);
            }
            let name = if cfg!(windows) {
                "goat2-host.exe"
            } else {
                "goat2-host"
            };
            let existing = target.join(name);
            let metadata = fs::symlink_metadata(&existing)
                .map_err(|_| "existing version has no host binary")?;
            if !metadata.is_file()
                || metadata.file_type().is_symlink()
                || digest(&existing)? != digest(&source.join(name))?
            {
                return Err(format!(
                    "version {version} already exists with different contents"
                ));
            }
            #[cfg(unix)]
            {
                let alias = target.join("goat2");
                let meta = fs::symlink_metadata(&alias)
                    .map_err(|_| "existing version has no goat2 alias")?;
                if meta.file_type().is_symlink() {
                    if fs::canonicalize(&alias).ok() != fs::canonicalize(&existing).ok() {
                        return Err("existing version has a different goat2 alias".into());
                    }
                    if digest(&alias)? != digest(&source.join("goat2"))? {
                        return Err("existing version has a different goat2 alias".into());
                    }
                } else if !meta.is_file() || digest(&alias)? != digest(&source.join("goat2"))? {
                    return Err("existing version has a different goat2 alias".into());
                }
            }
            let optional_bins: &[&str] = if cfg!(windows) {
                &[
                    "goat2.exe",
                    "goat2-acp-mcp-bridge.exe",
                    "goat2-screen-cell.exe",
                ]
            } else {
                &["goat2-acp-mcp-bridge", "goat2-screen-cell"]
            };
            for bin in optional_bins {
                let staged_bin = source.join(bin);
                let existing_bin = target.join(bin);
                match (
                    fs::symlink_metadata(&staged_bin),
                    fs::symlink_metadata(&existing_bin),
                ) {
                    (Ok(_), Ok(meta)) => {
                        if !meta.is_file()
                            || meta.file_type().is_symlink()
                            || digest(&existing_bin)? != digest(&staged_bin)?
                        {
                            return Err(format!(
                                "version {version} already exists with different {bin}"
                            ));
                        }
                    }
                    (Ok(_), Err(_)) => {
                        return Err(format!("version {version} already exists without {bin}"));
                    }
                    (Err(_), Ok(_)) => {
                        return Err(format!(
                            "version {version} already exists with unexpected {bin}"
                        ));
                    }
                    (Err(_), Err(_)) => {}
                }
            }
            Ok(target)
        }
        Err(e) => Err(format!("cannot publish version: {e}")),
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn rename_noreplace(from: &Path, to: &Path) -> io::Result<()> {
    rename_noreplace_with(from, to, raw_rename_noreplace)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn raw_rename_noreplace(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let from = std::ffi::CString::new(from.as_os_str().as_bytes())
        .map_err(|_| io::Error::other("NUL in path"))?;
    let to = std::ffi::CString::new(to.as_os_str().as_bytes())
        .map_err(|_| io::Error::other("NUL in path"))?;
    #[cfg(target_os = "linux")]
    // SAFETY: both strings are NUL-terminated and live through this syscall.
    let rc = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    #[cfg(target_os = "macos")]
    // SAFETY: both strings are NUL-terminated and live through this syscall.
    let rc = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn is_noreplace_unsupported(err: &io::Error) -> bool {
    match err.raw_os_error() {
        Some(libc::ENOSYS | libc::EINVAL | libc::EOPNOTSUPP) => true,
        #[cfg(target_os = "macos")]
        Some(libc::ENOTSUP) => true,
        _ => false,
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn rename_noreplace_with(
    from: &Path,
    to: &Path,
    raw: impl FnOnce(&Path, &Path) -> io::Result<()>,
) -> io::Result<()> {
    match raw(from, to) {
        Ok(()) => Ok(()),
        Err(err) if is_noreplace_unsupported(&err) => rename_noreplace_nfs_fallback(from, to),
        Err(err) => Err(err),
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn rename_noreplace_nfs_fallback(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let meta = fs::symlink_metadata(from)?;
    if meta.file_type().is_dir() {
        match fs::symlink_metadata(to) {
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "destination already exists",
                ));
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        return fs::rename(from, to).map_err(|e| {
            if matches!(e.raw_os_error(), Some(libc::ENOTEMPTY | libc::ENOTDIR)) {
                io::Error::new(io::ErrorKind::AlreadyExists, e)
            } else {
                e
            }
        });
    }
    let from_c = std::ffi::CString::new(from.as_os_str().as_bytes())
        .map_err(|_| io::Error::other("NUL in path"))?;
    let to_c = std::ffi::CString::new(to.as_os_str().as_bytes())
        .map_err(|_| io::Error::other("NUL in path"))?;
    // SAFETY: both paths are NUL-terminated and live through the syscall; flags=0 does not follow symlinks.
    if unsafe {
        libc::linkat(
            libc::AT_FDCWD,
            from_c.as_ptr(),
            libc::AT_FDCWD,
            to_c.as_ptr(),
            0,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `from_c` is NUL-terminated and lives through the syscall.
    if unsafe { libc::unlink(from_c.as_ptr()) } != 0 {
        let unlink_err = io::Error::last_os_error();
        if unlink_err.kind() != io::ErrorKind::NotFound {
            // SAFETY: `to_c` is NUL-terminated; roll back the newly created link on unlink failure.
            unsafe { libc::unlink(to_c.as_ptr()) };
            return Err(unlink_err);
        }
    }
    Ok(())
}

#[cfg(windows)]
pub(super) fn rename_noreplace(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    let from: Vec<u16> = from.as_os_str().encode_wide().chain(Some(0)).collect();
    let to: Vec<u16> = to.as_os_str().encode_wide().chain(Some(0)).collect();
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileW(from: *const u16, to: *const u16) -> i32;
    }
    // A scanner that opened a staged file a moment ago (the version probes run it) refuses the
    // move with os error 5/32/33 until it is done: retry briefly (crate::lock_retry, #4763).
    crate::lock_retry::retry_io(|| {
        // SAFETY: both paths are terminated UTF-16 buffers live through the call.
        if unsafe { MoveFileW(from.as_ptr(), to.as_ptr()) } != 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    })
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub(super) fn rename_noreplace(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::Error::other(
        "atomic version install is unsupported on this OS",
    ))
}

/// Whether this installation may put its launcher at `path`: nothing is there, or its own launcher, or the link of the
/// Linux desktop app, which gives its one name up to a server.
#[cfg(unix)]
fn launcher_slot_is_ours(path: &Path, versions: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Ok(m)
            if m.file_type().is_symlink()
                && fs::canonicalize(path).is_ok_and(|p| p.starts_with(versions) && p.is_file()) =>
        {
            Ok(())
        }
        Ok(_)
            if path.file_name().is_some_and(|name| name == "goat2")
                && crate::desktop_link::read(path).is_some() =>
        {
            Ok(())
        }
        Ok(_) => Err(format!(
            "another launcher is already at {}; it was left unchanged",
            path.display()
        )),
        Err(e) => Err(e.to_string()),
    }
}

/// Switch only launchers that belong to this installation, checking both names first.
#[cfg(unix)]
pub(super) fn check_launchers(prefix: &Path, bin: &Path) -> Result<(), String> {
    let versions = fs::canonicalize(prefix.join("versions")).map_err(|e| e.to_string())?;
    for name in ["goat2-host", "goat2"] {
        launcher_slot_is_ours(&bin.join(name), &versions)?;
    }
    Ok(())
}

#[cfg(windows)]
pub(super) fn check_launchers(prefix: &Path, _: &Path) -> Result<(), String> {
    use std::os::windows::fs::MetadataExt;
    for name in ["goat2-host", "goat2"] {
        let path = prefix.join("bin").join(format!("{name}.cmd"));
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Ok(m)
                if m.is_file()
                    && m.file_attributes() & 0x400 == 0
                    && fs::read_to_string(&path).ok().is_some_and(|s| {
                        s.lines().next() == Some("@rem GOAT2-HOST INSTALLER SHIM v1")
                    }) => {}
            Ok(_) => {
                return Err(format!(
                    "another launcher is already at {}; it was left unchanged",
                    path.display()
                ));
            }
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(())
}

#[cfg(not(any(unix, windows)))]
pub(super) fn check_launchers(_: &Path, _: &Path) -> Result<(), String> {
    Err("launcher updates are unsupported on this OS".into())
}

#[cfg(unix)]
pub fn switch_launchers(prefix: &Path, bin: &Path, target: &Path) -> Result<(), String> {
    use std::os::unix::fs::symlink;
    fs::create_dir_all(bin).map_err(|e| e.to_string())?;
    let versions = fs::canonicalize(prefix.join("versions")).map_err(|e| e.to_string())?;
    let target = fs::canonicalize(target).map_err(|e| e.to_string())?;
    if !target.starts_with(&versions) {
        return Err("target is outside managed versions".into());
    }
    let check = |path: &Path| launcher_slot_is_ours(path, &versions);
    for name in ["goat2-host", "goat2"] {
        check(&bin.join(name))?;
    }
    let mut names = vec!["goat2-host", "goat2"];
    // Atomically sync bundled `goat2-pen` and optional `goat2-pen-rust` launchers when shipped in
    // the version dir and the slot is absent or already managed under `<prefix>/versions` (never
    // clobbering an unmanaged install).
    for optional_pen in ["goat2-pen", "goat2-pen-rust"] {
        let bundled_pen = target.join(optional_pen);
        if fs::symlink_metadata(&bundled_pen)
            .is_ok_and(|m| m.is_file() && !m.file_type().is_symlink())
            && check(&bin.join(optional_pen)).is_ok()
        {
            names.push(optional_pen);
        }
    }
    for name in names {
        let path = bin.join(name);
        let staged = bin.join(format!(".goat2-link.{}", uuid::Uuid::new_v4().simple()));
        symlink(target.join(name), &staged).map_err(|e| e.to_string())?;
        let result =
            check(&path).and_then(|()| fs::rename(&staged, &path).map_err(|e| e.to_string()));
        let _ = fs::remove_file(&staged);
        result?;
    }
    Ok(())
}

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(super) fn windows_launcher_target(launcher_name: &str, has_cli_exe: bool) -> &'static str {
    if launcher_name == "goat2-pen" {
        "goat2-pen.exe"
    } else if launcher_name == "goat2-pen-rust" {
        "goat2-pen-rust.exe"
    } else if launcher_name == "goat2" && has_cli_exe {
        "goat2.exe"
    } else {
        "goat2-host.exe"
    }
}

#[cfg(windows)]
pub fn switch_launchers(prefix: &Path, _bin: &Path, target: &Path) -> Result<(), String> {
    use std::os::windows::{ffi::OsStrExt, fs::MetadataExt};
    const MARKER: &str = "@rem GOAT2-HOST INSTALLER SHIM v1";
    let versions = fs::canonicalize(prefix.join("versions")).map_err(|e| e.to_string())?;
    let target = fs::canonicalize(target).map_err(|e| e.to_string())?;
    if target.parent() != Some(versions.as_path()) {
        return Err("target is outside managed versions".into());
    }
    let version = target
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("invalid version")?;
    if !valid_version(version) {
        return Err("invalid version".into());
    }
    let has_cli_exe = fs::symlink_metadata(target.join("goat2.exe"))
        .is_ok_and(|m| m.is_file() && m.file_attributes() & 0x400 == 0);
    let bin = prefix.join("bin");
    fs::create_dir_all(&bin).map_err(|e| e.to_string())?;
    let check = |path: &Path| -> Result<(), String> {
        match fs::symlink_metadata(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Ok(m)
                if m.is_file()
                    && m.file_attributes() & 0x400 == 0
                    && fs::read_to_string(path)
                        .ok()
                        .is_some_and(|s| s.lines().next() == Some(MARKER)) =>
            {
                Ok(())
            }
            Ok(_) => Err(format!(
                "another launcher is already at {}; it was left unchanged",
                path.display()
            )),
            Err(e) => Err(e.to_string()),
        }
    };
    for name in ["goat2-host", "goat2"] {
        check(&bin.join(format!("{name}.cmd")))?;
    }
    let mut names = vec!["goat2-host", "goat2"];
    for (optional_pen, exe_name) in [
        ("goat2-pen", "goat2-pen.exe"),
        ("goat2-pen-rust", "goat2-pen-rust.exe"),
    ] {
        let has_pen_exe = fs::symlink_metadata(target.join(exe_name))
            .is_ok_and(|m| m.is_file() && m.file_attributes() & 0x400 == 0);
        if has_pen_exe && check(&bin.join(format!("{optional_pen}.cmd"))).is_ok() {
            names.push(optional_pen);
        }
    }
    for name in names {
        let path = bin.join(format!("{name}.cmd"));
        let tmp = bin.join(format!(".goat2-link.{}.cmd", uuid::Uuid::new_v4().simple()));
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .map_err(|e| e.to_string())?;
        let exe = windows_launcher_target(name, has_cli_exe);
        write!(
            f,
            "{MARKER}\r\n@echo off\r\n\"%~dp0..\\versions\\{version}\\{exe}\" %*\r\n"
        )
        .map_err(|e| e.to_string())?;
        drop(f);
        let result = check(&path).and_then(|()| {
            let a: Vec<u16> = tmp.as_os_str().encode_wide().chain(Some(0)).collect();
            let b: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
            #[link(name = "kernel32")]
            unsafe extern "system" {
                fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
            }
            // A scanner reading the old or the new shim refuses the replace for a moment.
            crate::lock_retry::retry_io(|| {
                // SAFETY: UTF-16 paths are NUL-terminated and valid throughout the call.
                if unsafe { MoveFileExW(a.as_ptr(), b.as_ptr(), 1) } == 0 {
                    Err(io::Error::last_os_error())
                } else {
                    Ok(())
                }
            })
            .map_err(|e| e.to_string())
        });
        let _ = fs::remove_file(&tmp);
        result?;
    }
    Ok(())
}

#[cfg(not(any(unix, windows)))]
pub fn switch_launchers(_: &Path, _: &Path, _: &Path) -> Result<(), String> {
    Err("launcher updates are unsupported on this OS".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_launcher_target_maps_both_go_and_rust_pen() {
        assert_eq!(windows_launcher_target("goat2-pen", true), "goat2-pen.exe");
        assert_eq!(
            windows_launcher_target("goat2-pen-rust", true),
            "goat2-pen-rust.exe"
        );
        assert_eq!(windows_launcher_target("goat2", true), "goat2.exe");
        assert_eq!(windows_launcher_target("goat2", false), "goat2-host.exe");
    }

    #[cfg(unix)]
    #[test]
    fn switch_launchers_syncs_optional_goat2_pen_rust_alongside_goat2_pen() {
        let dir = tempfile::tempdir().unwrap();
        let prefix = dir.path().join("prefix");
        let bin = dir.path().join("bin");
        let v1 = prefix.join("versions").join("v1");
        let v2 = prefix.join("versions").join("v2");
        for ver in [&v1, &v2] {
            fs::create_dir_all(ver).unwrap();
            for name in ["goat2-host", "goat2", "goat2-pen", "goat2-pen-rust"] {
                fs::write(ver.join(name), "bin").unwrap();
            }
        }
        switch_launchers(&prefix, &bin, &v1).unwrap();
        assert_eq!(
            fs::read_link(bin.join("goat2-pen-rust")).unwrap(),
            fs::canonicalize(&v1).unwrap().join("goat2-pen-rust")
        );
        switch_launchers(&prefix, &bin, &v2).unwrap();
        assert_eq!(
            fs::read_link(bin.join("goat2-pen-rust")).unwrap(),
            fs::canonicalize(&v2).unwrap().join("goat2-pen-rust")
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn rename_noreplace_falls_back_on_nfs_unsupported_errnos_and_rejects_existing_dst() {
        let dir = tempfile::tempdir().unwrap();
        let errnos: &[i32] = &[
            libc::ENOSYS,
            libc::EINVAL,
            libc::EOPNOTSUPP,
            #[cfg(target_os = "macos")]
            libc::ENOTSUP,
        ];
        for &errno in errnos {
            let src = dir.path().join(format!("src-file-{errno}"));
            let dst = dir.path().join(format!("dst-file-{errno}"));
            fs::write(&src, format!("payload-{errno}")).unwrap();
            rename_noreplace_with(&src, &dst, |_, _| Err(io::Error::from_raw_os_error(errno)))
                .unwrap();
            assert!(!src.exists());
            assert_eq!(
                fs::read_to_string(&dst).unwrap(),
                format!("payload-{errno}")
            );

            let clash = dir.path().join(format!("clash-file-{errno}"));
            fs::write(&clash, "new").unwrap();
            let err = rename_noreplace_with(&clash, &dst, |_, _| {
                Err(io::Error::from_raw_os_error(errno))
            })
            .unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
            assert!(clash.exists());
            assert_eq!(
                fs::read_to_string(&dst).unwrap(),
                format!("payload-{errno}")
            );

            let src_dir = dir.path().join(format!("src-dir-{errno}"));
            let dst_dir = dir.path().join(format!("dst-dir-{errno}"));
            fs::create_dir(&src_dir).unwrap();
            fs::write(src_dir.join("bin"), "v1").unwrap();
            rename_noreplace_with(&src_dir, &dst_dir, |_, _| {
                Err(io::Error::from_raw_os_error(errno))
            })
            .unwrap();
            assert!(!src_dir.exists());
            assert_eq!(fs::read_to_string(dst_dir.join("bin")).unwrap(), "v1");

            let clash_dir = dir.path().join(format!("clash-dir-{errno}"));
            fs::create_dir(&clash_dir).unwrap();
            let err = rename_noreplace_with(&clash_dir, &dst_dir, |_, _| {
                Err(io::Error::from_raw_os_error(errno))
            })
            .unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
            assert!(clash_dir.exists());
        }
        let other = rename_noreplace_with(
            &dir.path().join("missing"),
            &dir.path().join("unused"),
            |_, _| Err(io::Error::from_raw_os_error(libc::EACCES)),
        )
        .unwrap_err();
        assert_eq!(other.kind(), io::ErrorKind::PermissionDenied);
    }
}
