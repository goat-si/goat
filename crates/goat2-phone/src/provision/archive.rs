//! Archive path validation, ZIP/tar.gz inspection, safe extraction, and post-extract tree checks.

use std::path::{Component, Path, PathBuf};

use super::run_tool_bounded;
use super::types::{MAX_EXTRACTED_BYTES, ProvisionError};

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
    let mut clean = PathBuf::new();
    for component in Path::new(trimmed).components() {
        match component {
            Component::Normal(seg) if !seg.is_empty() => clean.push(seg),
            Component::CurDir => {}
            _ => return Err(ProvisionError::UnsafeArchiveEntry(raw.to_owned())),
        }
    }
    Ok(clean)
}

/// Pure-Rust ZIP Central Directory validator rejecting traversal, symlinks, encryption,
/// and zip bombs exceeding [`MAX_EXTRACTED_BYTES`] before extraction.
pub fn validate_zip_archive(archive_path: &Path) -> Result<(), ProvisionError> {
    let data = std::fs::read(archive_path)
        .map_err(|e| ProvisionError::ExtractFailed(format!("read zip: {e}")))?;
    if data.len() < 22 {
        return Err(ProvisionError::ExtractFailed(
            "zip archive truncated".into(),
        ));
    }
    let search_start = data.len().saturating_sub(65_557);
    let eocd = (search_start..=data.len() - 22)
        .rev()
        .find(|&pos| {
            &data[pos..pos + 4] == b"PK\x05\x06"
                && pos + 22 + u16::from_le_bytes([data[pos + 20], data[pos + 21]]) as usize
                    == data.len()
        })
        .ok_or_else(|| {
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
        .ok_or_else(|| ProvisionError::ExtractFailed("invalid zip central directory".into()))?;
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
                "zip entry '{name}' has unsupported file type 0o{unix_mode:o}"
            )));
        }
        total_uncompressed = total_uncompressed
            .checked_add(uncompressed)
            .ok_or_else(|| ProvisionError::UnsafeArchiveEntry("zip size overflow".into()))?;
        if total_uncompressed > MAX_EXTRACTED_BYTES {
            return Err(ProvisionError::UnsafeArchiveEntry(format!(
                "zip archive exceeds max extracted bytes ({MAX_EXTRACTED_BYTES})"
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

fn tar_program() -> PathBuf {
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

async fn validate_tar_gz_archive(archive_path: &Path) -> Result<(), ProvisionError> {
    let tar = tar_program();
    let list = run_tool_bounded(&tar, &[Path::new("-tzf"), archive_path]).await?;
    if !list.status.success() {
        return Err(ProvisionError::ExtractFailed(format!(
            "tar -tzf failed: {}",
            String::from_utf8_lossy(&list.stderr).trim()
        )));
    }
    let mut count = 0usize;
    for line in String::from_utf8_lossy(&list.stdout).lines() {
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

/// Validates and safely extracts a verified archive into `dest_dir`, rejecting traversal,
/// symlinks, hardlinks, special files, and zip bombs.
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

fn verify_extracted_tree_safe(root: &Path) -> Result<u64, ProvisionError> {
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
                        "extracted tree exceeds max size ({MAX_EXTRACTED_BYTES})"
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
