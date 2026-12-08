//! Atomic replace and remove of the unit file, guarded by a snapshot of what was there.
use super::*;

#[cfg(target_os = "linux")]
pub(super) fn atomic_rename(from: &Path, to: &Path, flags: u32) -> Result<(), String> {
    use std::os::unix::ffi::OsStrExt;
    let from =
        std::ffi::CString::new(from.as_os_str().as_bytes()).map_err(|_| "NUL in unit path")?;
    let to = std::ffi::CString::new(to.as_os_str().as_bytes()).map_err(|_| "NUL in unit path")?;
    // SAFETY: both pointers reference live NUL-terminated paths; renameat2 copies them.
    let rc = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            flags,
        )
    };
    if rc == 0 {
        return Ok(());
    }
    let e = std::io::Error::last_os_error();
    if matches!(
        e.raw_os_error(),
        Some(libc::ENOSYS | libc::EINVAL | libc::EOPNOTSUPP)
    ) {
        Err(format!(
            "filesystem does not support safe atomic service-unit rename: {e}"
        ))
    } else {
        Err(format!("atomic service-unit rename: {e}"))
    }
}

pub(super) struct UnitSnapshot {
    pub(super) body: String,
    #[cfg(unix)]
    pub(super) _held: std::fs::File,
    // Identity is compared only by the Linux atomic replace/remove paths.
    #[cfg(target_os = "linux")]
    pub(super) device: u64,
    #[cfg(target_os = "linux")]
    pub(super) inode: u64,
}
#[cfg(unix)]
pub(super) fn snapshot_unit(path: &Path, dir: &Path) -> Result<UnitSnapshot, String> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|e| format!("open unit: {e}"))?;
    let meta = file.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("unit is not a regular file".into());
    }
    let mut body = String::new();
    file.read_to_string(&mut body).map_err(|e| e.to_string())?;
    if !validate_definition(&body, dir) {
        return Err("foreign or unparsable unit".into());
    }
    Ok(UnitSnapshot {
        body,
        #[cfg(target_os = "linux")]
        device: std::os::unix::fs::MetadataExt::dev(&meta),
        #[cfg(target_os = "linux")]
        inode: std::os::unix::fs::MetadataExt::ino(&meta),
        _held: file,
    })
}
#[cfg(not(unix))]
pub(super) fn snapshot_unit(_: &Path, _: &Path) -> Result<UnitSnapshot, String> {
    Err("safe unit verification is unsupported on this OS".into())
}

#[cfg(target_os = "linux")]
pub(super) fn displaced_matches(path: &Path, original: &UnitSnapshot, dir: &Path) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    if !meta.is_file() || meta.file_type().is_symlink() {
        return false;
    }
    snapshot_unit(path, dir).is_ok_and(|moved| {
        moved.device == original.device
            && moved.inode == original.inode
            && moved.body == original.body
    })
}

#[cfg(not(target_os = "linux"))]
pub(super) fn displaced_matches(_: &Path, _: &UnitSnapshot, _: &Path) -> bool {
    false
}

#[cfg(target_os = "linux")]
pub(super) fn replace_unit(
    ctx: &Context<'_>,
    tmp: &Path,
    original: Option<&UnitSnapshot>,
) -> Result<(), String> {
    ctx.runner.before_boundary(
        if original.is_some() {
            "replace"
        } else {
            "create"
        },
        &ctx.unit_path,
    );
    if let Some(original) = original {
        if let Err(e) = atomic_rename(tmp, &ctx.unit_path, libc::RENAME_EXCHANGE) {
            return Err(format!(
                "{e}; preserve {} and {}",
                ctx.unit_path.display(),
                tmp.display()
            ));
        }
        if !displaced_matches(tmp, original, ctx.dir) {
            // Simulate a competing editor at the former rollback boundary in tests.
            // Never exchange back: there is no atomic proof that the public entry is ours.
            ctx.runner
                .before_boundary("rollback_exchange", &ctx.unit_path);
            // Another editor may have replaced the public entry during rollback.
            // Retain both entries; never unlink an uncertain displaced file.
            return Err(format!(
                "service definition changed at replacement; refusing change; preserve {} and {}",
                ctx.unit_path.display(),
                tmp.display()
            ));
        }
        std::fs::remove_file(tmp).map_err(|e| format!("remove replaced unit: {e}"))?;
    } else {
        if let Err(e) = atomic_rename(tmp, &ctx.unit_path, libc::RENAME_NOREPLACE) {
            return Err(format!(
                "{e}; preserve {} and {}",
                ctx.unit_path.display(),
                tmp.display()
            ));
        }
    }
    Ok(())
}
#[cfg(not(target_os = "linux"))]
pub(super) fn replace_unit(
    _: &Context<'_>,
    _: &Path,
    _: Option<&UnitSnapshot>,
) -> Result<(), String> {
    Err("safe atomic service-unit rename is unsupported on this OS".into())
}

#[cfg(target_os = "linux")]
pub(super) fn remove_unit(ctx: &Context<'_>, original: &UnitSnapshot) -> Result<(), String> {
    let dir = ctx.unit_path.parent().ok_or("unit has no parent")?;
    let saved = dir.join(format!(
        ".goat2-remove-{}.tmp",
        uuid::Uuid::new_v4().simple()
    ));
    ctx.runner.before_boundary("remove", &ctx.unit_path);
    atomic_rename(&ctx.unit_path, &saved, libc::RENAME_NOREPLACE)?;
    if !displaced_matches(&saved, original, ctx.dir) {
        if let Err(e) = atomic_rename(&saved, &ctx.unit_path, libc::RENAME_NOREPLACE) {
            return Err(format!(
                "unit changed; rollback failed, preserve {}: {e}",
                saved.display()
            ));
        }
        return Err("service definition changed at removal; refusing change".into());
    }
    std::fs::remove_file(saved).map_err(|e| format!("remove unit: {e}"))
}
#[cfg(not(target_os = "linux"))]
pub(super) fn remove_unit(_: &Context<'_>, _: &UnitSnapshot) -> Result<(), String> {
    Err("safe atomic service-unit rename is unsupported on this OS".into())
}
