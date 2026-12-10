use super::*;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct VerifiedCacheManifest {
    pub(super) driver_version: String,
    pub(super) platform: String,
    pub(super) archive_name: String,
    pub(super) archive_sha256: String,
    pub(super) files: BTreeMap<String, String>,
}

pub(super) fn expected_version_line() -> String {
    format!("cua-driver {}", pin::DRIVER_VERSION)
}

pub(super) fn hex_lower(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

pub(super) fn sha256_file_sync(path: &Path) -> Result<String, ProvisionError> {
    if !is_regular_non_symlink_file(path) {
        return Err(ProvisionError::Io(format!(
            "{} is not a regular non-symlink file",
            path.display()
        )));
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = opts
        .open(path)
        .map_err(|e| ProvisionError::Io(format!("open {}: {e}", path.display())))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| ProvisionError::Io(format!("read {}: {e}", path.display())))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex_lower(&hasher.finalize()))
}

pub(super) fn is_regular_non_symlink_file(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_file())
}

pub(super) fn is_real_directory(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_dir())
}

pub(super) fn ensure_private_dir(dir: &Path) -> Result<(), ProvisionError> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
        builder.mode(0o700);
        builder
            .create(dir)
            .map_err(|e| ProvisionError::Io(format!("create {}: {e}", dir.display())))?;
        let meta = std::fs::symlink_metadata(dir)
            .map_err(|e| ProvisionError::Io(format!("stat {}: {e}", dir.display())))?;
        // SAFETY: geteuid has no preconditions and cannot fail.
        let me = unsafe { libc::geteuid() };
        if !meta.file_type().is_dir() || meta.uid() != me {
            return Err(ProvisionError::Io(format!(
                "{} is not a directory owned by this user",
                dir.display()
            )));
        }
        if meta.mode() & 0o077 != 0 {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
                .map_err(|e| ProvisionError::Io(format!("chmod {}: {e}", dir.display())))?;
        }
        Ok(())
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        builder
            .create(dir)
            .map_err(|e| ProvisionError::Io(format!("create {}: {e}", dir.display())))?;
        let meta = std::fs::symlink_metadata(dir)
            .map_err(|e| ProvisionError::Io(format!("stat {}: {e}", dir.display())))?;
        if !meta.file_type().is_dir()
            || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
        {
            return Err(ProvisionError::Io(format!(
                "{} is a symlink or reparse point, refusing private dir",
                dir.display()
            )));
        }
        Ok(())
    }
    #[cfg(not(any(unix, windows)))]
    {
        builder
            .create(dir)
            .map_err(|e| ProvisionError::Io(format!("create {}: {e}", dir.display())))
    }
}

pub(super) fn create_private_file(path: &Path) -> Result<std::fs::File, ProvisionError> {
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    opts.open(path)
        .map_err(|e| ProvisionError::Io(format!("create {}: {e}", path.display())))
}

/// Validates a download URL is strictly HTTPS without control characters or whitespace.
pub fn validate_https_url(url: &str) -> Result<(), ProvisionError> {
    if !url.starts_with("https://")
        || url.len() <= "https://".len()
        || url.bytes().any(|b| b <= 0x20 || b == 0x7f)
    {
        return Err(ProvisionError::InvalidUrl(url.to_owned()));
    }
    Ok(())
}

/// Validates a single archive entry path against traversal, absolute paths, drive letters, and
/// backslashes.
pub fn validate_archive_entry_path(raw: &str) -> Result<PathBuf, ProvisionError> {
    let trimmed = raw.trim_end_matches('/');
    if trimmed.is_empty() || trimmed == "." {
        return Ok(PathBuf::new());
    }
    if raw.contains('\0') || raw.contains('\\') || raw.starts_with('/') {
        return Err(ProvisionError::UnsafeArchiveEntry(raw.to_owned()));
    }
    let bytes = raw.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(ProvisionError::UnsafeArchiveEntry(raw.to_owned()));
    }
    let path = Path::new(trimmed);
    let mut clean = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(seg) => {
                if seg.is_empty() {
                    return Err(ProvisionError::UnsafeArchiveEntry(raw.to_owned()));
                }
                clean.push(seg);
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(ProvisionError::UnsafeArchiveEntry(raw.to_owned()));
            }
        }
    }
    Ok(clean)
}

/// Pure-Rust ZIP Central Directory validator: rejects path traversal, absolute paths, drive
/// prefixes, Unix symlinks/special files, encrypted entries, and zip bombs exceeding
/// [MAX_EXTRACTED_BYTES] BEFORE any extractor runs.
pub fn validate_zip_archive(archive_path: &Path) -> Result<(), ProvisionError> {
    let data = std::fs::read(archive_path)
        .map_err(|e| ProvisionError::ExtractFailed(format!("read zip: {e}")))?;
    if data.len() < 22 {
        return Err(ProvisionError::ExtractFailed(
            "zip archive truncated".into(),
        ));
    }
    // Locate End of Central Directory record (signature 0x06054b50) within the trailing 64 KiB + 22.
    let search_start = data.len().saturating_sub(65_557);
    let mut eocd_pos = None;
    for pos in (search_start..=data.len() - 22).rev() {
        if &data[pos..pos + 4] == b"PK\x05\x06" {
            let comment_len = u16::from_le_bytes([data[pos + 20], data[pos + 21]]) as usize;
            if pos + 22 + comment_len == data.len() {
                eocd_pos = Some(pos);
                break;
            }
        }
    }
    let eocd = eocd_pos.ok_or_else(|| {
        ProvisionError::ExtractFailed("zip archive missing End of Central Directory".into())
    })?;
    let entry_count = u16::from_le_bytes([data[eocd + 10], data[eocd + 11]]) as usize;
    let cd_size = u32::from_le_bytes([
        data[eocd + 12],
        data[eocd + 13],
        data[eocd + 14],
        data[eocd + 15],
    ]) as usize;
    let cd_offset = u32::from_le_bytes([
        data[eocd + 16],
        data[eocd + 17],
        data[eocd + 18],
        data[eocd + 19],
    ]) as usize;
    if entry_count == 0 {
        return Err(ProvisionError::ExtractFailed("zip archive is empty".into()));
    }
    let cd_end = cd_offset
        .checked_add(cd_size)
        .filter(|end| *end <= eocd)
        .ok_or_else(|| {
            ProvisionError::ExtractFailed("invalid zip central directory bounds".into())
        })?;

    let mut cursor = cd_offset;
    let mut total_uncompressed: u64 = 0;
    for _ in 0..entry_count {
        if cursor + 46 > cd_end || &data[cursor..cursor + 4] != b"PK\x01\x02" {
            return Err(ProvisionError::ExtractFailed(
                "corrupt zip central directory entry".into(),
            ));
        }
        let flags = u16::from_le_bytes([data[cursor + 8], data[cursor + 9]]);
        if flags & 0x0001 != 0 {
            return Err(ProvisionError::UnsafeArchiveEntry(
                "encrypted zip entry refused".into(),
            ));
        }
        let uncompressed = u32::from_le_bytes([
            data[cursor + 24],
            data[cursor + 25],
            data[cursor + 26],
            data[cursor + 27],
        ]) as u64;
        let name_len = u16::from_le_bytes([data[cursor + 28], data[cursor + 29]]) as usize;
        let extra_len = u16::from_le_bytes([data[cursor + 30], data[cursor + 31]]) as usize;
        let comment_len = u16::from_le_bytes([data[cursor + 32], data[cursor + 33]]) as usize;
        let ext_attr = u32::from_le_bytes([
            data[cursor + 38],
            data[cursor + 39],
            data[cursor + 40],
            data[cursor + 41],
        ]);
        let name_start = cursor + 46;
        let name_end = name_start
            .checked_add(name_len)
            .filter(|end| *end <= cd_end)
            .ok_or_else(|| ProvisionError::ExtractFailed("truncated zip entry filename".into()))?;
        let name = std::str::from_utf8(&data[name_start..name_end]).map_err(|_| {
            ProvisionError::UnsafeArchiveEntry("non-UTF-8 zip entry filename".into())
        })?;
        validate_archive_entry_path(name)?;

        let unix_mode = (ext_attr >> 16) & 0o170000;
        if unix_mode != 0 && unix_mode != 0o100000 && unix_mode != 0o040000 {
            return Err(ProvisionError::UnsafeArchiveEntry(format!(
                "zip entry '{name}' has unsupported file type mode 0o{unix_mode:o}"
            )));
        }

        total_uncompressed = total_uncompressed
            .checked_add(uncompressed)
            .ok_or_else(|| {
                ProvisionError::UnsafeArchiveEntry("zip uncompressed size overflow".into())
            })?;
        if total_uncompressed > MAX_EXTRACTED_BYTES {
            return Err(ProvisionError::UnsafeArchiveEntry(format!(
                "zip archive exceeds maximum extracted size ({MAX_EXTRACTED_BYTES} bytes)"
            )));
        }

        cursor = name_end
            .checked_add(extra_len)
            .and_then(|v| v.checked_add(comment_len))
            .filter(|end| *end <= cd_end)
            .ok_or_else(|| ProvisionError::ExtractFailed("truncated zip entry metadata".into()))?;
    }
    Ok(())
}

pub(super) async fn run_tool_bounded(
    program: &Path,
    args: &[&Path],
) -> Result<std::process::Output, ProvisionError> {
    let mut cmd = tokio::process::Command::new(program);
    goat2_engine_api::spawn_guard::NoConsoleWindow::no_console_window(&mut cmd);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);

    let child = goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn())
        .map_err(|e| ProvisionError::ExtractFailed(format!("spawn {}: {e}", program.display())))?;
    match tokio::time::timeout(TOOL_TIMEOUT, child.wait_with_output()).await {
        Ok(Ok(out)) => Ok(out),
        Ok(Err(e)) => Err(ProvisionError::ExtractFailed(e.to_string())),
        Err(_) => Err(ProvisionError::ExtractFailed(format!(
            "{} timed out after {}s",
            program.display(),
            TOOL_TIMEOUT.as_secs()
        ))),
    }
}

pub(super) fn tar_program() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        if let Some(root) = std::env::var_os("SystemRoot") {
            let sys = PathBuf::from(root).join("System32").join("tar.exe");
            if sys.is_file() {
                return sys;
            }
        }
        PathBuf::from("tar.exe")
    }
    #[cfg(not(target_os = "windows"))]
    {
        for candidate in ["/usr/bin/tar", "/bin/tar"] {
            let p = Path::new(candidate);
            if p.is_file() {
                return p.to_path_buf();
            }
        }
        PathBuf::from("tar")
    }
}

/// Pre-extraction validator for `.tar.gz` archives: checks every entry path and rejects symlinks,
/// hardlinks, FIFOs, and device nodes BEFORE extraction.
pub async fn validate_tar_gz_archive(archive_path: &Path) -> Result<(), ProvisionError> {
    let tar = tar_program();
    let list = run_tool_bounded(&tar, &[Path::new("-tzf"), archive_path]).await?;
    if !list.status.success() {
        return Err(ProvisionError::ExtractFailed(format!(
            "tar -tzf failed: {}",
            String::from_utf8_lossy(&list.stderr).trim()
        )));
    }
    let names_out = String::from_utf8_lossy(&list.stdout);
    let mut count = 0usize;
    for line in names_out.lines() {
        if line.is_empty() {
            continue;
        }
        count += 1;
        validate_archive_entry_path(line)?;
    }
    if count == 0 {
        return Err(ProvisionError::ExtractFailed(
            "tar.gz archive is empty".into(),
        ));
    }

    let verbose = run_tool_bounded(&tar, &[Path::new("-tvzf"), archive_path]).await?;
    if !verbose.status.success() {
        return Err(ProvisionError::ExtractFailed(format!(
            "tar -tvzf failed: {}",
            String::from_utf8_lossy(&verbose.stderr).trim()
        )));
    }
    for line in String::from_utf8_lossy(&verbose.stdout).lines() {
        let trimmed = line.trim_start();
        if trimmed.is_empty() {
            continue;
        }
        let first = trimmed.as_bytes()[0];
        if first != b'-' && first != b'd' {
            return Err(ProvisionError::UnsafeArchiveEntry(format!(
                "tar entry is not a regular file or directory: {trimmed}"
            )));
        }
    }
    Ok(())
}

/// Safely validates and extracts a verified archive into `dest_dir` (which must already exist and
/// be empty). Refuses traversal, absolute paths, symlinks, hardlinks, and zip bombs.
pub async fn safe_extract_archive(
    archive_path: &Path,
    is_zip: bool,
    dest_dir: &Path,
) -> Result<(), ProvisionError> {
    if is_zip {
        let path = archive_path.to_path_buf();
        tokio::task::spawn_blocking(move || validate_zip_archive(&path))
            .await
            .map_err(|e| ProvisionError::ExtractFailed(e.to_string()))??;
        let out = if cfg!(windows) {
            let tar = tar_program();
            run_tool_bounded(
                &tar,
                &[Path::new("-xf"), archive_path, Path::new("-C"), dest_dir],
            )
            .await?
        } else {
            run_tool_bounded(
                Path::new("unzip"),
                &[Path::new("-qo"), archive_path, Path::new("-d"), dest_dir],
            )
            .await?
        };
        if !out.status.success() {
            return Err(ProvisionError::ExtractFailed(format!(
                "zip extraction failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            )));
        }
    } else {
        validate_tar_gz_archive(archive_path).await?;
        let tar = tar_program();
        let out = run_tool_bounded(
            &tar,
            &[Path::new("-xzf"), archive_path, Path::new("-C"), dest_dir],
        )
        .await?;
        if !out.status.success() {
            return Err(ProvisionError::ExtractFailed(format!(
                "tar extraction failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            )));
        }
    }

    let check_dir = dest_dir.to_path_buf();
    tokio::task::spawn_blocking(move || verify_extracted_tree_safe(&check_dir))
        .await
        .map_err(|e| ProvisionError::ExtractFailed(e.to_string()))??;
    Ok(())
}

/// Post-extraction audit: rejects any symlink, hardlink (`nlink > 1`), special file, or
/// oversized extracted tree.
pub(super) fn verify_extracted_tree_safe(root: &Path) -> Result<u64, ProvisionError> {
    let mut total: u64 = 0;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = std::fs::read_dir(&dir)
            .map_err(|e| ProvisionError::Io(format!("read_dir {}: {e}", dir.display())))?;
        for entry in entries {
            let entry = entry.map_err(|e| ProvisionError::Io(e.to_string()))?;
            let path = entry.path();
            let meta = std::fs::symlink_metadata(&path)
                .map_err(|e| ProvisionError::Io(format!("stat {}: {e}", path.display())))?;
            if meta.file_type().is_symlink() {
                return Err(ProvisionError::UnsafeArchiveEntry(format!(
                    "extracted symlink refused: {}",
                    path.display()
                )));
            }
            if meta.file_type().is_dir() {
                stack.push(path);
            } else if meta.file_type().is_file() {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt;
                    if meta.nlink() > 1 {
                        return Err(ProvisionError::UnsafeArchiveEntry(format!(
                            "extracted hardlink refused: {}",
                            path.display()
                        )));
                    }
                }
                total = total.checked_add(meta.len()).ok_or_else(|| {
                    ProvisionError::UnsafeArchiveEntry("extracted size overflow".into())
                })?;
                if total > MAX_EXTRACTED_BYTES {
                    return Err(ProvisionError::UnsafeArchiveEntry(format!(
                        "extracted tree exceeds maximum size ({MAX_EXTRACTED_BYTES} bytes)"
                    )));
                }
            } else {
                return Err(ProvisionError::UnsafeArchiveEntry(format!(
                    "extracted special file refused: {}",
                    path.display()
                )));
            }
        }
    }
    Ok(total)
}

/// Verifies every required companion exists under `root` as a regular non-symlink file and
/// confirms `cua-driver --version` matches [pin::DRIVER_VERSION].
pub(super) async fn verify_driver_directory(
    root: &Path,
    platform: TargetPlatform,
    ops: &dyn ProvisionOps,
) -> Result<PathBuf, ProvisionError> {
    for rel in platform.required_entries() {
        let full = root.join(rel);
        if !is_regular_non_symlink_file(&full) {
            return Err(ProvisionError::MissingCompanion {
                rel_path: (*rel).to_owned(),
            });
        }
    }
    let driver = root.join(platform.driver_file_name());
    let got = ops.read_driver_version(&driver).await?;
    let want = expected_version_line();
    if got != want {
        return Err(ProvisionError::VersionMismatch {
            expected: want,
            actual: got,
        });
    }
    Ok(driver)
}

/// Verifies an existing cached installation against `.verified-manifest.json`, current file
/// SHA-256 hashes, regular non-symlink invariants, companions, and `--version`.
pub(super) async fn verify_cached_driver(
    cache_dir: &Path,
    platform: TargetPlatform,
    ops: &dyn ProvisionOps,
) -> Result<PathBuf, ProvisionError> {
    verify_cached_driver_with_archive(cache_dir, platform, platform.archive(), ops).await
}

pub(super) async fn verify_cached_driver_with_archive(
    cache_dir: &Path,
    platform: TargetPlatform,
    archive: pin::Archive,
    ops: &dyn ProvisionOps,
) -> Result<PathBuf, ProvisionError> {
    if !is_real_directory(cache_dir) {
        return Err(ProvisionError::NotProvisioned(
            "cache directory absent".into(),
        ));
    }
    let manifest_path = cache_dir.join(VERIFIED_MANIFEST_FILE);
    if !is_regular_non_symlink_file(&manifest_path) {
        return Err(ProvisionError::NotProvisioned(
            "cache lacks verified manifest".into(),
        ));
    }
    let raw = std::fs::read_to_string(&manifest_path)
        .map_err(|e| ProvisionError::Io(format!("read cache manifest: {e}")))?;
    let manifest: VerifiedCacheManifest = serde_json::from_str(&raw)
        .map_err(|e| ProvisionError::Io(format!("corrupt cache manifest: {e}")))?;
    if manifest.driver_version != pin::DRIVER_VERSION
        || manifest.platform != platform.key()
        || manifest.archive_name != archive.name
        || manifest.archive_sha256 != archive.sha256
    {
        return Err(ProvisionError::Sha256Mismatch {
            expected: archive.sha256.to_owned(),
            actual: manifest.archive_sha256,
        });
    }
    let dir_owned = cache_dir.to_path_buf();
    let manifest_files = manifest.files.clone();
    tokio::task::spawn_blocking(move || -> Result<(), ProvisionError> {
        for rel in platform.required_entries() {
            let expected_hash =
                manifest_files
                    .get(*rel)
                    .ok_or_else(|| ProvisionError::MissingCompanion {
                        rel_path: (*rel).to_owned(),
                    })?;
            let file_path = dir_owned.join(rel);
            if !is_regular_non_symlink_file(&file_path) {
                return Err(ProvisionError::MissingCompanion {
                    rel_path: (*rel).to_owned(),
                });
            }
            let actual_hash = sha256_file_sync(&file_path)?;
            if actual_hash != *expected_hash {
                return Err(ProvisionError::Sha256Mismatch {
                    expected: expected_hash.clone(),
                    actual: actual_hash,
                });
            }
        }
        Ok(())
    })
    .await
    .map_err(|e| ProvisionError::Io(e.to_string()))??;

    verify_driver_directory(cache_dir, platform, ops).await
}
