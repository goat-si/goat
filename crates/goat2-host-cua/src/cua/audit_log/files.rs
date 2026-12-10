use super::*;

pub(super) fn open_file(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .create(true)
            .append(true)
            .read(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(not(unix))]
    {
        // On Windows `append(true)` omits FILE_WRITE_DATA, which makes `set_len` fail with
        // ERROR_ACCESS_DENIED during torn-tail recovery and partial-write rollback. Writers are
        // serialized under the lock and seek to EOF before appending.
        options.create(true).write(true).read(true);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "audit path is not a regular file",
        ));
    }
    Ok(file)
}

pub(super) fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let from_c = CString::new(from.as_os_str().as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid source path"))?;
        let to_c = CString::new(to.as_os_str().as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid target path"))?;
        // SAFETY: both pointers are NUL-terminated C strings valid for the duration of the syscall.
        if unsafe { libc::renamex_np(from_c.as_ptr(), to_c.as_ptr(), libc::RENAME_EXCL) } == 0 {
            return Ok(());
        }
        Err(io::Error::last_os_error())
    }
    #[cfg(target_os = "linux")]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let from_c = CString::new(from.as_os_str().as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid source path"))?;
        let to_c = CString::new(to.as_os_str().as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid target path"))?;
        // SAFETY: both pointers are NUL-terminated C strings valid for the duration of the syscall.
        if unsafe {
            libc::renameat2(
                libc::AT_FDCWD,
                from_c.as_ptr(),
                libc::AT_FDCWD,
                to_c.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        } == 0
        {
            return Ok(());
        }
        let err = io::Error::last_os_error();
        if matches!(
            err.raw_os_error(),
            Some(libc::ENOSYS | libc::EINVAL | libc::EOPNOTSUPP)
        ) {
            std::fs::hard_link(from, to)?;
            if let Err(unlink_err) = std::fs::remove_file(from) {
                let _ = std::fs::remove_file(to);
                return Err(unlink_err);
            }
            return Ok(());
        }
        Err(err)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        match std::fs::symlink_metadata(to) {
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "rotation target exists",
                ));
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
        std::fs::rename(from, to)
    }
}

pub(super) fn sync_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        File::open(dir)?.sync_all()
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        Ok(())
    }
}

pub(super) fn generations(dir: &Path) -> io::Result<Vec<(u64, PathBuf)>> {
    let mut result = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let Some(suffix) = name.strip_prefix(PREFIX) else {
            continue;
        };
        if suffix.len() == 20 && suffix.bytes().all(|b| b.is_ascii_digit()) {
            if !entry.file_type()?.is_file() {
                continue;
            }
            let number = suffix.parse::<u64>().map_err(io::Error::other)?;
            result.push((number, entry.path()));
        }
    }
    result.sort_by_key(|(number, _)| *number);
    Ok(result)
}

pub(super) struct PruneError {
    pub(super) err: io::Error,
    pub(super) dir_sync_failed: bool,
}

pub(super) fn prune_to(dir: &Path, max_generations: usize) -> Result<(), PruneError> {
    let entries = generations(dir).map_err(|err| PruneError {
        err,
        dir_sync_failed: false,
    })?;
    let excess = entries.len().saturating_sub(max_generations);
    let mut first_err: Option<io::Error> = None;
    let mut dir_sync_failed = false;
    for (_, path) in entries.into_iter().take(excess) {
        match std::fs::remove_file(path) {
            Ok(()) => {
                if let Err(err) = sync_dir(dir) {
                    dir_sync_failed = true;
                    if first_err.is_none() {
                        first_err = Some(err);
                    }
                }
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => {
                if first_err.is_none() {
                    first_err = Some(err);
                }
            }
        }
    }
    match first_err {
        Some(err) => Err(PruneError {
            err,
            dir_sync_failed,
        }),
        None => Ok(()),
    }
}

pub(super) fn rotate_files(
    dir: &Path,
    state: &mut WriterState,
    #[cfg(test)] fault: &Mutex<Option<TestFault>>,
) -> Result<(), AuditFailure> {
    let entries =
        generations(dir).map_err(|err| AuditFailure::rotation("list_generations", &err))?;
    let next = entries
        .last()
        .map_or(Some(1), |(n, _)| n.checked_add(1))
        .ok_or_else(AuditFailure::rotation_exhausted)?;
    let active = dir.join(ACTIVE);
    let archive = dir.join(format!("{PREFIX}{next:020}"));
    match std::fs::symlink_metadata(&archive) {
        Ok(_) => {
            return Err(AuditFailure::rotation(
                "target_exists",
                &io::Error::new(io::ErrorKind::AlreadyExists, "rotation target exists"),
            ));
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(AuditFailure::rotation("inspect_target", &err)),
    }
    // Reclaim excess generations before creating the next archive so rotation stays within
    // the 4-generation cap even in a tight/full directory and fails closed if pruning fails.
    if entries.len() >= GENERATIONS
        && let Err(prune_err) = prune_to(dir, GENERATIONS.saturating_sub(1))
    {
        if prune_err.dir_sync_failed {
            state.pending_dir_sync = true;
        }
        return Err(AuditFailure::prune("pre_rotate_prune", &prune_err.err));
    }
    drop(state.file.take());
    #[cfg(test)]
    let rename_res = if take_fault(fault, TestFault::RenameFull) {
        Err(io::Error::new(
            io::ErrorKind::StorageFull,
            "injected full directory on rename",
        ))
    } else {
        rename_no_replace(&active, &archive)
    };
    #[cfg(not(test))]
    let rename_res = rename_no_replace(&active, &archive);
    if let Err(err) = rename_res {
        match open_file(&active).and_then(recover) {
            Ok(file) => state.file = Some(file),
            Err(reopen_err) => {
                tracing::error!(
                    target: "goat2_host::cua::audit",
                    io_kind = ?reopen_err.kind(),
                    "computer-use audit active reopen failed after rotation rename error"
                );
            }
        }
        return Err(AuditFailure::rotation("rename", &err));
    }
    let rename_sync_err = sync_dir(dir).err();
    if let Some(err) = rename_sync_err.as_ref() {
        tracing::warn!(
            target: "goat2_host::cua::audit",
            io_kind = ?err.kind(),
            "computer-use audit directory sync failed after rename"
        );
    }
    #[cfg(test)]
    rotation_test_handshake();
    #[cfg(test)]
    let mut restore_should_fail = false;
    #[cfg(test)]
    let open_res = if take_fault(fault, TestFault::CreateActiveFull) {
        Err(io::Error::new(
            io::ErrorKind::StorageFull,
            "injected full directory on create active",
        ))
    } else if take_fault(fault, TestFault::CreateActiveAndRestoreFail) {
        restore_should_fail = true;
        Err(io::Error::new(
            io::ErrorKind::StorageFull,
            "injected full directory on create active",
        ))
    } else {
        open_file(&active).and_then(recover)
    };
    #[cfg(not(test))]
    let open_res = open_file(&active).and_then(recover);
    match open_res {
        Ok(file) => {
            state.file = Some(file);
            state.pending_rotation = false;
            #[cfg(test)]
            let post_sync_res = if take_fault(fault, TestFault::SyncDirFail) {
                Err(io::Error::new(
                    io::ErrorKind::ReadOnlyFilesystem,
                    "injected directory sync failure after rotation",
                ))
            } else {
                sync_dir(dir)
            };
            #[cfg(not(test))]
            let post_sync_res = sync_dir(dir);
            let dir_sync_err = post_sync_res.err().or(rename_sync_err);
            state.pending_dir_sync = dir_sync_err.is_some();
            #[cfg(test)]
            let prune_res = if take_fault(fault, TestFault::PostRotatePruneFail) {
                Err(PruneError {
                    err: io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "injected post-rotate prune failure",
                    ),
                    dir_sync_failed: false,
                })
            } else {
                prune_to(dir, GENERATIONS)
            };
            #[cfg(not(test))]
            let prune_res = prune_to(dir, GENERATIONS);
            if let Err(prune_err) = prune_res {
                if prune_err.dir_sync_failed {
                    state.pending_dir_sync = true;
                }
                state.pending_prune = true;
                return Err(AuditFailure::prune("post_rotate_prune", &prune_err.err));
            }
            state.pending_prune = false;
            if let Some(err) = dir_sync_err {
                return Err(AuditFailure::rotation("sync_dir", &err));
            }
            Ok(())
        }
        Err(open_err) => {
            // Restore the old name so existing records remain intact and future retries can
            // succeed once space or permissions recover, while still failing closed now.
            #[cfg(test)]
            let restore_res = if restore_should_fail {
                Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "injected restore failure",
                ))
            } else {
                rename_no_replace(&archive, &active)
                    .and_then(|()| open_file(&active).and_then(recover))
            };
            #[cfg(not(test))]
            let restore_res = rename_no_replace(&archive, &active)
                .and_then(|()| open_file(&active).and_then(recover));
            match restore_res {
                Ok(file) => {
                    if let Err(sync_err) = sync_dir(dir) {
                        state.pending_dir_sync = true;
                        tracing::error!(
                            target: "goat2_host::cua::audit",
                            io_kind = ?sync_err.kind(),
                            "computer-use audit directory sync failed after restore"
                        );
                    }
                    state.file = Some(file);
                }
                Err(restore_err) => {
                    tracing::error!(
                        target: "goat2_host::cua::audit",
                        io_kind = ?restore_err.kind(),
                        "computer-use audit restore failed after active open error; writer closed"
                    );
                }
            }
            Err(AuditFailure::rotation("create_active", &open_err))
        }
    }
}
