//! Verified sidecar cache inspection, owner-only filesystem helpers, locking, and atomic install.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::pin::{self, ArchiveDescriptor};

use super::archive::safe_extract_archive;
use super::types::{
    ANDROID_DEX_FILE, DOWNLOAD_TIMEOUT, MAX_ARCHIVE_BYTES, ProvisionError, ProvisionOps,
    ProvisionRequest, TargetPlatform, VERIFIED_MANIFEST_FILE, cache_dir_for, expected_version_line,
    version_matches,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct VerifiedCacheManifest {
    sidecar_version: String,
    platform: String,
    archive_name: String,
    archive_sha256: String,
    files: BTreeMap<String, String>,
}

pub(super) fn hex_lower(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

pub(super) fn is_regular_non_symlink_file(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_file())
}

fn is_real_directory(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_dir())
}

pub(crate) fn sha256_file_sync(path: &Path) -> Result<String, ProvisionError> {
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

fn ensure_private_dir(dir: &Path) -> Result<(), ProvisionError> {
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
        if !meta.file_type().is_dir() {
            return Err(ProvisionError::Io(format!(
                "{} is not a real directory",
                dir.display()
            )));
        }
        // Verify directory ownership safely without unsafe geteuid() via a create_new probe file.
        let probe = dir.join(format!(
            ".owner-probe-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        let probe_file = create_private_file(&probe)?;
        let probe_uid = probe_file
            .metadata()
            .map_err(|e| ProvisionError::Io(format!("stat probe: {e}")))?
            .uid();
        drop(probe_file);
        let _ = std::fs::remove_file(&probe);
        if meta.uid() != probe_uid {
            return Err(ProvisionError::Io(format!(
                "{} is not owned by the current user",
                dir.display()
            )));
        }
        if meta.mode() & 0o077 != 0 {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
                .map_err(|e| ProvisionError::Io(format!("chmod {}: {e}", dir.display())))?;
        }
        Ok(())
    }
    #[cfg(not(unix))]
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

pub(super) fn resolve_companion_dex(
    exe_dir: &Path,
    packaged: bool,
    dev_dex_override: Option<&Path>,
) -> Option<PathBuf> {
    let beside = exe_dir.join(ANDROID_DEX_FILE);
    if is_regular_non_symlink_file(&beside) {
        return Some(beside);
    }
    if !packaged
        && let Some(override_path) = dev_dex_override
        && is_regular_non_symlink_file(override_path)
    {
        return Some(override_path.to_path_buf());
    }
    None
}

pub(super) async fn verify_cached_sidecar(
    cache_dir: &Path,
    platform: TargetPlatform,
    archive: ArchiveDescriptor,
    ops: &dyn ProvisionOps,
) -> Result<PathBuf, ProvisionError> {
    let Some(expected_archive_sha) = archive.sha256 else {
        return Err(ProvisionError::UnpinnedRelease {
            platform: platform.key().to_owned(),
        });
    };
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
    if manifest.sidecar_version != pin::SIDECAR_VERSION
        || manifest.platform != platform.key()
        || manifest.archive_name != archive.name
        || manifest.archive_sha256 != expected_archive_sha
    {
        return Err(ProvisionError::Sha256Mismatch {
            expected: expected_archive_sha.to_owned(),
            actual: manifest.archive_sha256,
        });
    }
    let bin_name = platform.binary_file_name();
    let expected_bin_hash =
        manifest.files.get(bin_name).cloned().ok_or_else(|| {
            ProvisionError::NotProvisioned("manifest missing sidecar binary".into())
        })?;
    let bin_path = cache_dir.join(bin_name);
    let check_path = bin_path.clone();
    let actual_hash = tokio::task::spawn_blocking(move || sha256_file_sync(&check_path))
        .await
        .map_err(|e| ProvisionError::Io(e.to_string()))??;
    if actual_hash != expected_bin_hash {
        return Err(ProvisionError::Sha256Mismatch {
            expected: expected_bin_hash,
            actual: actual_hash,
        });
    }
    let got_ver = ops.read_sidecar_version(&bin_path).await?;
    if !version_matches(&got_ver) {
        return Err(ProvisionError::VersionMismatch {
            expected: expected_version_line(),
            actual: got_ver,
        });
    }
    Ok(bin_path)
}

struct PartDirGuard(PathBuf);

impl Drop for PartDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct InstallLockGuard(std::fs::File);

impl Drop for InstallLockGuard {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

async fn acquire_install_lock(lock_path: &Path) -> Result<InstallLockGuard, ProvisionError> {
    let lock_path = lock_path.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let mut opts = std::fs::OpenOptions::new();
        opts.read(true).write(true).create(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        let file = opts
            .open(&lock_path)
            .map_err(|e| ProvisionError::LockFailed(e.to_string()))?;
        file.lock()
            .map_err(|e| ProvisionError::LockFailed(e.to_string()))?;
        Ok(InstallLockGuard(file))
    })
    .await
    .map_err(|e| ProvisionError::LockFailed(e.to_string()))?
}

static IN_PROCESS_INSTALL_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn find_extracted_payload_root(extract_dir: &Path, platform: TargetPlatform) -> PathBuf {
    let bin = platform.binary_file_name();
    if is_regular_non_symlink_file(&extract_dir.join(bin)) {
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
            && is_regular_non_symlink_file(&children[0].join(bin))
        {
            return children.remove(0);
        }
    }
    extract_dir.to_path_buf()
}

pub(super) async fn auto_install_pinned(
    req: &ProvisionRequest<'_>,
    archive: ArchiveDescriptor,
    expected_sha: &str,
    ops: &dyn ProvisionOps,
) -> Result<PathBuf, ProvisionError> {
    let _in_proc = IN_PROCESS_INSTALL_LOCK.lock().await;
    let cache_dir = cache_dir_for(req.data_dir, req.platform);
    let version_dir = cache_dir
        .parent()
        .ok_or_else(|| ProvisionError::Io("cache dir has no parent".into()))?;
    ensure_private_dir(version_dir)?;

    let lock_path = version_dir.join(format!("{}.install.lock", req.platform.key()));
    let _lock = acquire_install_lock(&lock_path).await?;

    // Re-check cache after acquiring the install lock.
    if let Ok(exe) = verify_cached_sidecar(&cache_dir, req.platform, archive, ops).await {
        return Ok(exe);
    }

    let nonce = uuid::Uuid::new_v4().simple();
    let part_dir = version_dir.join(format!(
        "{}.part-{}-{}",
        req.platform.key(),
        std::process::id(),
        nonce
    ));
    ensure_private_dir(&part_dir)?;
    let _part_guard = PartDirGuard(part_dir.clone());

    let archive_path = part_dir.join(archive.name);
    let url = pin::archive_download_url(archive);
    let actual_sha = ops
        .download_to_file(&url, &archive_path, MAX_ARCHIVE_BYTES, DOWNLOAD_TIMEOUT)
        .await?;
    if !actual_sha.eq_ignore_ascii_case(expected_sha) {
        return Err(ProvisionError::Sha256Mismatch {
            expected: expected_sha.to_owned(),
            actual: actual_sha,
        });
    }

    let extract_dir = part_dir.join("extracted");
    ensure_private_dir(&extract_dir)?;
    safe_extract_archive(&archive_path, req.platform.is_zip(), &extract_dir).await?;

    let payload_root = find_extracted_payload_root(&extract_dir, req.platform);
    let bin_name = req.platform.binary_file_name();
    let staged_bin = payload_root.join(bin_name);
    if !is_regular_non_symlink_file(&staged_bin) {
        return Err(ProvisionError::ExtractFailed(format!(
            "extracted archive missing {bin_name}"
        )));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&staged_bin, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| ProvisionError::Io(format!("chmod {}: {e}", staged_bin.display())))?;
    }

    let got_ver = ops.read_sidecar_version(&staged_bin).await?;
    if !version_matches(&got_ver) {
        return Err(ProvisionError::VersionMismatch {
            expected: expected_version_line(),
            actual: got_ver,
        });
    }

    let mut files = BTreeMap::new();
    let bin_hash = {
        let p = staged_bin.clone();
        tokio::task::spawn_blocking(move || sha256_file_sync(&p))
            .await
            .map_err(|e| ProvisionError::Io(e.to_string()))??
    };
    files.insert(bin_name.to_owned(), bin_hash);
    let dex_candidate = payload_root.join(ANDROID_DEX_FILE);
    if is_regular_non_symlink_file(&dex_candidate) {
        let dex_hash = tokio::task::spawn_blocking(move || sha256_file_sync(&dex_candidate))
            .await
            .map_err(|e| ProvisionError::Io(e.to_string()))??;
        files.insert(ANDROID_DEX_FILE.to_owned(), dex_hash);
    }

    let manifest = VerifiedCacheManifest {
        sidecar_version: pin::SIDECAR_VERSION.to_owned(),
        platform: req.platform.key().to_owned(),
        archive_name: archive.name.to_owned(),
        archive_sha256: expected_sha.to_owned(),
        files,
    };
    let manifest_bytes = serde_json::to_vec_pretty(&manifest)
        .map_err(|e| ProvisionError::Io(format!("serialize manifest: {e}")))?;
    let mut mf = create_private_file(&payload_root.join(VERIFIED_MANIFEST_FILE))?;
    std::io::Write::write_all(&mut mf, &manifest_bytes)
        .map_err(|e| ProvisionError::Io(format!("write manifest: {e}")))?;
    drop(mf);

    if std::fs::symlink_metadata(&cache_dir).is_ok() {
        let _ = std::fs::remove_dir_all(&cache_dir);
    }
    std::fs::rename(&payload_root, &cache_dir).map_err(|e| {
        ProvisionError::Io(format!(
            "atomic rename {} -> {}: {e}",
            payload_root.display(),
            cache_dir.display()
        ))
    })?;

    Ok(cache_dir.join(bin_name))
}
