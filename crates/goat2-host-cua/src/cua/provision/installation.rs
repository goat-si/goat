use super::*;

/// RAII cleanup for `<dest>.part-<pid>-<nonce>` staging directories.
pub(super) struct PartDirGuard(PathBuf);

impl Drop for PartDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Exclusive cross-process lock guard for atomic driver installation (`WL-107`).
///
/// - Unix: kernel `flock(LOCK_EX)` on an `O_NOFOLLOW` `0600` file descriptor (auto-released by
///   kernel on crash).
/// - Windows: kernel `LockFileEx(LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY)` on an open
///   file handle (auto-released by kernel on `TerminateProcess` / crash, preventing permanent
///   deadlock).
pub(super) struct InstallLockGuard {
    #[cfg(any(unix, windows))]
    _file: std::fs::File,
    #[cfg(not(any(unix, windows)))]
    path: PathBuf,
}

#[cfg(not(any(unix, windows)))]
impl Drop for InstallLockGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Evaluates whether an on-disk `.install.lock` file is stale (written before `boot_time_ms` or
/// owned by a PID that is no longer alive) so crashed installs recover cleanly (`WL-107`).
#[cfg(any(not(any(unix, windows)), test))]
pub(crate) fn is_install_lock_stale<F, B>(
    lock_path: &Path,
    is_process_alive: F,
    boot_time_ms: B,
) -> bool
where
    F: Fn(u32) -> bool,
    B: Fn() -> u64,
{
    let Ok(meta) = std::fs::symlink_metadata(lock_path) else {
        return false;
    };
    if !meta.file_type().is_file() {
        return false;
    }
    let boot_cutoff = boot_time_ms().saturating_sub(5_000);
    if boot_cutoff > 0
        && let Ok(modified) = meta.modified()
        && let Ok(dur) = modified.duration_since(std::time::UNIX_EPOCH)
    {
        let mtime_ms = dur.as_millis().min(u128::from(u64::MAX)) as u64;
        if mtime_ms < boot_cutoff {
            return true;
        }
    }
    let Ok(content) = std::fs::read_to_string(lock_path) else {
        return false;
    };
    let trimmed = content.trim();
    let pid = trimmed.parse::<u32>().ok().or_else(|| {
        serde_json::from_str::<serde_json::Value>(trimmed)
            .ok()
            .and_then(|v| v.get("pid").and_then(serde_json::Value::as_u64))
            .and_then(|p| u32::try_from(p).ok())
    });
    match pid {
        Some(p) if p > 0 => !is_process_alive(p),
        _ => false,
    }
}

/// Attempts to prune a stale `.install.lock` file (only when [is_install_lock_stale] returns true).
#[cfg(any(not(any(unix, windows)), test))]
pub(crate) fn recover_stale_install_lock_with<F, B>(
    lock_path: &Path,
    is_process_alive: F,
    boot_time_ms: B,
) -> bool
where
    F: Fn(u32) -> bool,
    B: Fn() -> u64,
{
    if is_install_lock_stale(lock_path, is_process_alive, boot_time_ms) {
        std::fs::remove_file(lock_path).is_ok()
    } else {
        false
    }
}

pub(super) async fn acquire_install_lock(
    lock_path: &Path,
) -> Result<InstallLockGuard, ProvisionError> {
    let lock_path = lock_path.to_path_buf();
    tokio::task::spawn_blocking(move || {
        #[cfg(unix)]
        {
            use std::io::Write;
            use std::os::fd::AsRawFd;
            use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
            let mut file = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW)
                .open(&lock_path)
                .map_err(|e| ProvisionError::LockFailed(e.to_string()))?;
            let meta = file
                .metadata()
                .map_err(|e| ProvisionError::LockFailed(e.to_string()))?;
            if !meta.file_type().is_file() {
                return Err(ProvisionError::LockFailed(format!(
                    "{} is not a regular file",
                    lock_path.display()
                )));
            }
            if meta.mode() & 0o077 != 0 {
                let _ =
                    std::fs::set_permissions(&lock_path, std::fs::Permissions::from_mode(0o600));
            }
            // SAFETY: file descriptor is open and valid for the duration of flock.
            if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } != 0 {
                return Err(ProvisionError::LockFailed(
                    std::io::Error::last_os_error().to_string(),
                ));
            }
            let _ = file.set_len(0);
            let _ = writeln!(file, "{}", std::process::id());
            let _ = file.sync_all();
            Ok(InstallLockGuard { _file: file })
        }
        #[cfg(windows)]
        {
            use std::io::Write;
            use std::os::windows::io::AsRawHandle;
            const LOCKFILE_FAIL_IMMEDIATELY: u32 = 0x0000_0001;
            const LOCKFILE_EXCLUSIVE_LOCK: u32 = 0x0000_0002;
            #[repr(C)]
            struct Overlapped {
                internal: usize,
                internal_high: usize,
                offset: u32,
                offset_high: u32,
                h_event: *mut std::ffi::c_void,
            }
            #[link(name = "kernel32")]
            unsafe extern "system" {
                fn LockFileEx(
                    h_file: *mut std::ffi::c_void,
                    dw_flags: u32,
                    dw_reserved: u32,
                    n_number_of_bytes_to_lock_low: u32,
                    n_number_of_bytes_to_lock_high: u32,
                    lp_overlapped: *mut Overlapped,
                ) -> i32;
            }
            let mut file = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(&lock_path)
                .map_err(|e| ProvisionError::LockFailed(e.to_string()))?;
            let deadline = std::time::Instant::now() + Duration::from_secs(60);
            loop {
                let mut overlapped = Overlapped {
                    internal: 0,
                    internal_high: 0,
                    offset: 0,
                    offset_high: 0,
                    h_event: std::ptr::null_mut(),
                };
                // SAFETY: `file` is open and valid; `LockFileEx` locks byte 0 exclusively and
                // Windows automatically releases the kernel lock if this process terminates.
                let locked = unsafe {
                    LockFileEx(
                        file.as_raw_handle(),
                        LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY,
                        0,
                        1,
                        0,
                        &mut overlapped,
                    )
                };
                if locked != 0 {
                    let _ = file.set_len(0);
                    let _ = writeln!(file, "{}", std::process::id());
                    let _ = file.sync_all();
                    return Ok(InstallLockGuard { _file: file });
                }
                if std::time::Instant::now() >= deadline {
                    return Err(ProvisionError::LockFailed(format!(
                        "timed out waiting for {}",
                        lock_path.display()
                    )));
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        #[cfg(not(any(unix, windows)))]
        {
            use std::io::Write;
            let deadline = std::time::Instant::now() + Duration::from_secs(60);
            loop {
                match std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&lock_path)
                {
                    Ok(mut f) => {
                        let _ = writeln!(f, "{}", std::process::id());
                        return Ok(InstallLockGuard { path: lock_path });
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                        if recover_stale_install_lock_with(
                            &lock_path,
                            super::helper::default_process_alive,
                            super::helper::default_boot_time_ms,
                        ) {
                            continue;
                        }
                        if std::time::Instant::now() >= deadline {
                            return Err(ProvisionError::LockFailed(format!(
                                "timed out waiting for {}",
                                lock_path.display()
                            )));
                        }
                        std::thread::sleep(Duration::from_millis(50));
                    }
                    Err(e) => return Err(ProvisionError::LockFailed(e.to_string())),
                }
            }
        }
    })
    .await
    .map_err(|e| ProvisionError::LockFailed(e.to_string()))?
}

/// Locates the payload directory inside an extracted archive (either `extract_dir` directly or a
/// single top-level wrapper folder inside it).
pub(super) fn find_extracted_payload_root(extract_dir: &Path, platform: TargetPlatform) -> PathBuf {
    let driver = platform.driver_file_name();
    if is_regular_non_symlink_file(&extract_dir.join(driver)) {
        return extract_dir.to_path_buf();
    }
    if let Ok(entries) = std::fs::read_dir(extract_dir) {
        let mut children: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                !p.file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with('.'))
            })
            .collect();
        children.sort();
        if children.len() == 1
            && is_real_directory(&children[0])
            && is_regular_non_symlink_file(&children[0].join(driver))
        {
            return children.remove(0);
        }
    }
    extract_dir.to_path_buf()
}

pub(super) static IN_PROCESS_INSTALL_LOCK: tokio::sync::Mutex<()> =
    tokio::sync::Mutex::const_new(());

pub(super) fn remove_path_any(path: &Path) {
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        let _ = if meta.file_type().is_dir() {
            std::fs::remove_dir_all(path)
        } else {
            std::fs::remove_file(path)
        };
    }
}

/// Atomically swaps a pre-verified staged directory (`payload_root`) into `dest_dir`, keeping a
/// `.previous` rollback backup (`previous_dir`) and running a live post-swap `--version` probe on
/// the active binary. Rolls back to `previous_dir` automatically if the rename or live probe fails.
pub(super) async fn swap_staged_into_cache(
    payload_root: &Path,
    dest_dir: &Path,
    previous_dir: &Path,
    platform: TargetPlatform,
    ops: &dyn ProvisionOps,
) -> Result<PathBuf, ProvisionError> {
    let version_dir = dest_dir
        .parent()
        .ok_or_else(|| ProvisionError::Io("cache directory has no parent".into()))?;
    let nonce = uuid::Uuid::new_v4().simple();
    let old_prev = if std::fs::symlink_metadata(previous_dir).is_ok() {
        let displaced = version_dir.join(format!(
            "{}.prev-old-{}-{}",
            platform.key(),
            std::process::id(),
            nonce
        ));
        std::fs::rename(previous_dir, &displaced).map_err(|e| {
            ProvisionError::Io(format!(
                "rotate prior backup {} -> {}: {e}",
                previous_dir.display(),
                displaced.display()
            ))
        })?;
        Some(displaced)
    } else {
        None
    };

    let moved_current_to_previous = if std::fs::symlink_metadata(dest_dir).is_ok() {
        if let Err(err) = std::fs::rename(dest_dir, previous_dir) {
            if let Some(ref displaced) = old_prev {
                let _ = std::fs::rename(displaced, previous_dir);
            }
            return Err(ProvisionError::Io(format!(
                "backup active cache {} -> {}: {err}",
                dest_dir.display(),
                previous_dir.display()
            )));
        }
        true
    } else {
        false
    };

    if let Err(err) = std::fs::rename(payload_root, dest_dir) {
        if moved_current_to_previous {
            let _ = std::fs::rename(previous_dir, dest_dir);
        }
        if let Some(ref displaced) = old_prev {
            let _ = std::fs::rename(displaced, previous_dir);
        }
        return Err(ProvisionError::Io(format!(
            "atomic rename {} -> {}: {err}",
            payload_root.display(),
            dest_dir.display()
        )));
    }

    // Live post-swap `--version` and companion verification on the newly active cache directory.
    match verify_driver_directory(dest_dir, platform, ops).await {
        Ok(exe) => {
            if let Some(displaced) = old_prev {
                remove_path_any(&displaced);
            }
            Ok(exe)
        }
        Err(probe_err) => {
            let failed = version_dir.join(format!(
                "{}.failed-{}-{}",
                platform.key(),
                std::process::id(),
                nonce
            ));
            if std::fs::rename(dest_dir, &failed).is_ok() {
                remove_path_any(&failed);
            } else {
                remove_path_any(dest_dir);
            }
            if moved_current_to_previous {
                let _ = std::fs::rename(previous_dir, dest_dir);
            }
            if let Some(displaced) = old_prev {
                let _ = std::fs::rename(&displaced, previous_dir);
            }
            Err(probe_err)
        }
    }
}

/// Copies a verified bundled driver from an ephemeral Linux AppImage mount into the stable managed
/// cache directory so desktop portal and screenshot grants tied to executable path survive restarts.
pub(super) async fn materialize_bundled_to_cache(
    bundled_dir: &Path,
    data_dir: &Path,
    platform: TargetPlatform,
    ops: &dyn ProvisionOps,
) -> Result<ProvisionedDriver, ProvisionError> {
    let bundled_owned = bundled_dir.to_path_buf();
    let bundled_hashes = tokio::task::spawn_blocking(
        move || -> Result<BTreeMap<String, String>, ProvisionError> {
            let mut files = BTreeMap::new();
            for rel in platform.required_entries() {
                let full = bundled_owned.join(rel);
                if !is_regular_non_symlink_file(&full) {
                    return Err(ProvisionError::MissingCompanion {
                        rel_path: (*rel).to_owned(),
                    });
                }
                files.insert((*rel).to_owned(), sha256_file_sync(&full)?);
            }
            Ok(files)
        },
    )
    .await
    .map_err(|e| ProvisionError::Io(e.to_string()))??;

    let dest_dir = cache_dir_for(data_dir, platform);
    if cached_matches_file_hashes(&dest_dir, &bundled_hashes).await
        && let Ok(exe) = verify_driver_directory(&dest_dir, platform, ops).await
    {
        return Ok(ProvisionedDriver {
            executable: exe,
            root_dir: dest_dir,
            source: ProvisionSource::BundledMaterialized,
            platform,
        });
    }

    let _in_proc = IN_PROCESS_INSTALL_LOCK.lock().await;
    let base_dir = data_dir.join("cua-driver");
    let version_dir = base_dir.join(pin::DRIVER_VERSION);
    ensure_private_dir(&base_dir)?;
    ensure_private_dir(&version_dir)?;

    let lock_path = base_dir.join(format!(
        ".install-{}-{}.lock",
        pin::DRIVER_VERSION,
        platform.key()
    ));
    let _file_lock = acquire_install_lock(&lock_path).await?;

    // Double-check under the exclusive lock in case another process already materialized it.
    if cached_matches_file_hashes(&dest_dir, &bundled_hashes).await
        && let Ok(exe) = verify_driver_directory(&dest_dir, platform, ops).await
    {
        return Ok(ProvisionedDriver {
            executable: exe,
            root_dir: dest_dir,
            source: ProvisionSource::BundledMaterialized,
            platform,
        });
    }

    let nonce = uuid::Uuid::new_v4().simple();
    let part_root = version_dir.join(format!(
        "{}.part-{}-{}",
        platform.key(),
        std::process::id(),
        nonce
    ));
    ensure_private_dir(&part_root)?;
    let _part_guard = PartDirGuard(part_root.clone());

    let src_root = bundled_dir.to_path_buf();
    let stage_root = part_root.join("payload");
    let hashes_for_manifest = bundled_hashes.clone();
    tokio::task::spawn_blocking(move || -> Result<(), ProvisionError> {
        ensure_private_dir(&stage_root)?;
        for rel in platform.required_entries() {
            let src = src_root.join(rel);
            let dst = stage_root.join(rel);
            if let Some(parent) = dst.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| ProvisionError::Io(format!("mkdir {}: {e}", parent.display())))?;
            }
            std::fs::copy(&src, &dst).map_err(|e| {
                ProvisionError::Io(format!("copy {} -> {}: {e}", src.display(), dst.display()))
            })?;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for rel in platform.executable_entries() {
                let p = stage_root.join(rel);
                if is_regular_non_symlink_file(&p) {
                    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755))
                        .map_err(|e| ProvisionError::Io(format!("chmod {}: {e}", p.display())))?;
                }
            }
        }
        let mut bundle_digest = Sha256::new();
        for (rel, digest) in &hashes_for_manifest {
            bundle_digest.update(rel.as_bytes());
            bundle_digest.update(b"=");
            bundle_digest.update(digest.as_bytes());
            bundle_digest.update(b"\n");
        }
        let manifest = VerifiedCacheManifest {
            driver_version: pin::DRIVER_VERSION.to_owned(),
            platform: platform.key().to_owned(),
            archive_name: "bundled-appimage".to_owned(),
            archive_sha256: hex_lower(&bundle_digest.finalize()),
            files: hashes_for_manifest,
        };
        let mut f = create_private_file(&stage_root.join(VERIFIED_MANIFEST_FILE))?;
        use std::io::Write;
        let json = serde_json::to_string_pretty(&manifest)
            .map_err(|e| ProvisionError::Io(e.to_string()))?;
        f.write_all(json.as_bytes())
            .and_then(|()| f.sync_all())
            .map_err(|e| ProvisionError::Io(e.to_string()))?;
        Ok(())
    })
    .await
    .map_err(|e| ProvisionError::Io(e.to_string()))??;

    let stage_payload = part_root.join("payload");
    verify_driver_directory(&stage_payload, platform, ops).await?;

    let previous_dir = previous_cache_dir_for(data_dir, platform);
    let exe =
        swap_staged_into_cache(&stage_payload, &dest_dir, &previous_dir, platform, ops).await?;
    Ok(ProvisionedDriver {
        executable: exe,
        root_dir: dest_dir,
        source: ProvisionSource::BundledMaterialized,
        platform,
    })
}

pub(super) async fn cached_matches_file_hashes(
    cache_dir: &Path,
    expected_hashes: &BTreeMap<String, String>,
) -> bool {
    if !is_real_directory(cache_dir) {
        return false;
    }
    let dir = cache_dir.to_path_buf();
    let expected = expected_hashes.clone();
    tokio::task::spawn_blocking(move || {
        for (rel, want_hash) in &expected {
            let full = dir.join(rel);
            if !is_regular_non_symlink_file(&full) {
                return false;
            }
            let Ok(got_hash) = sha256_file_sync(&full) else {
                return false;
            };
            if got_hash != *want_hash {
                return false;
            }
        }
        true
    })
    .await
    .unwrap_or(false)
}

/// Atomically downloads, verifies, extracts, and installs the pinned `cua-driver` archive into
/// `<data_dir>/cua-driver/<DRIVER_VERSION>/<platform>/`.
pub(super) async fn atomic_install_to_cache(
    data_dir: &Path,
    platform: TargetPlatform,
    ops: &dyn ProvisionOps,
) -> Result<ProvisionedDriver, ProvisionError> {
    atomic_install_with_archive(data_dir, platform, platform.archive(), ops).await
}

pub(super) async fn atomic_install_with_archive(
    data_dir: &Path,
    platform: TargetPlatform,
    archive: pin::Archive,
    ops: &dyn ProvisionOps,
) -> Result<ProvisionedDriver, ProvisionError> {
    let _in_proc = IN_PROCESS_INSTALL_LOCK.lock().await;

    let base_dir = data_dir.join("cua-driver");
    let version_dir = base_dir.join(pin::DRIVER_VERSION);
    ensure_private_dir(&base_dir)?;
    ensure_private_dir(&version_dir)?;

    let lock_path = base_dir.join(format!(
        ".install-{}-{}.lock",
        pin::DRIVER_VERSION,
        platform.key()
    ));
    let _file_lock = acquire_install_lock(&lock_path).await?;

    let dest_dir = cache_dir_for(data_dir, platform);
    // Double-check after acquiring the exclusive lock in case another installer just completed.
    if let Ok(exe) = verify_cached_driver_with_archive(&dest_dir, platform, archive, ops).await {
        return Ok(ProvisionedDriver {
            executable: exe,
            root_dir: dest_dir,
            source: ProvisionSource::VerifiedCache,
            platform,
        });
    }

    let url = archive_download_url(archive);
    validate_https_url(&url)?;

    let nonce = uuid::Uuid::new_v4().simple();
    let part_root = version_dir.join(format!(
        "{}.part-{}-{}",
        platform.key(),
        std::process::id(),
        nonce
    ));
    ensure_private_dir(&part_root)?;
    let _part_guard = PartDirGuard(part_root.clone());

    let downloaded_archive = part_root.join(archive.name);
    let actual_sha = ops
        .download_to_file(
            &url,
            &downloaded_archive,
            MAX_ARCHIVE_BYTES,
            DOWNLOAD_TIMEOUT,
        )
        .await?;
    // Re-hash on disk independently of the transport return value BEFORE any extraction!
    let archive_path_for_hash = downloaded_archive.clone();
    let disk_sha = tokio::task::spawn_blocking(move || sha256_file_sync(&archive_path_for_hash))
        .await
        .map_err(|e| ProvisionError::Io(e.to_string()))??;
    if actual_sha != archive.sha256 || disk_sha != archive.sha256 {
        return Err(ProvisionError::Sha256Mismatch {
            expected: archive.sha256.to_owned(),
            actual: disk_sha,
        });
    }

    let extract_dir = part_root.join("extracted");
    ensure_private_dir(&extract_dir)?;
    safe_extract_archive(&downloaded_archive, platform.is_zip(), &extract_dir).await?;
    let _ = std::fs::remove_file(&downloaded_archive);

    let payload_root = find_extracted_payload_root(&extract_dir, platform);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for rel in platform.executable_entries() {
            let p = payload_root.join(rel);
            if is_regular_non_symlink_file(&p) {
                std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755))
                    .map_err(|e| ProvisionError::Io(format!("chmod {}: {e}", p.display())))?;
            }
        }
    }

    verify_driver_directory(&payload_root, platform, ops).await?;

    // Compute per-file SHA-256 digests and write `.verified-manifest.json` before atomic swap.
    let payload_for_manifest = payload_root.clone();
    tokio::task::spawn_blocking(move || -> Result<(), ProvisionError> {
        let mut files = BTreeMap::new();
        for rel in platform.required_entries() {
            let digest = sha256_file_sync(&payload_for_manifest.join(rel))?;
            files.insert((*rel).to_owned(), digest);
        }
        let manifest = VerifiedCacheManifest {
            driver_version: pin::DRIVER_VERSION.to_owned(),
            platform: platform.key().to_owned(),
            archive_name: archive.name.to_owned(),
            archive_sha256: archive.sha256.to_owned(),
            files,
        };
        let mut f = create_private_file(&payload_for_manifest.join(VERIFIED_MANIFEST_FILE))?;
        use std::io::Write;
        let json = serde_json::to_string_pretty(&manifest)
            .map_err(|e| ProvisionError::Io(e.to_string()))?;
        f.write_all(json.as_bytes())
            .and_then(|()| f.sync_all())
            .map_err(|e| ProvisionError::Io(e.to_string()))?;
        Ok(())
    })
    .await
    .map_err(|e| ProvisionError::Io(e.to_string()))??;

    // Atomic swap keeping `.previous` rollback backup + live post-swap `--version` probe.
    let previous_dir = previous_cache_dir_for(data_dir, platform);
    let exe =
        swap_staged_into_cache(&payload_root, &dest_dir, &previous_dir, platform, ops).await?;

    Ok(ProvisionedDriver {
        executable: exe,
        root_dir: dest_dir,
        source: ProvisionSource::AutoInstalled,
        platform,
    })
}
