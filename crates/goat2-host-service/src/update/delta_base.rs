//! The base a delta update patches from: the verified archive of the activated version, kept as
//! `<prefix>/delta-base/<version>/<asset>`. One version is kept. The folder is private to this user,
//! and a link or anything but a regular file in its place is refused, never followed.
use super::*;
use goat2_host_kit::delta_ota::{
    DeltaError, DeltaLimits, encode_sha256_hex, hash_regular_file, regular_dir_exists,
};

/// The cache folder in the install prefix.
pub const DELTA_BASE_DIR: &str = "delta-base";

/// A cached archive and the digest it has now.
#[derive(Debug)]
pub(super) struct DeltaBase {
    pub path: PathBuf,
    pub sha256: String,
}

/// The cached archive of `version`, hashed. None when nothing is cached. A symlink, a folder or a
/// special file where the cache, the version or the archive belongs is [DeltaError::UnsafePath].
pub(super) fn lookup(
    prefix: &Path,
    version: &str,
    asset: &str,
) -> Result<Option<DeltaBase>, DeltaError> {
    if !valid_version(version) {
        return Ok(None);
    }
    let root = prefix.join(DELTA_BASE_DIR);
    let dir = root.join(version);
    if !regular_dir_exists(&root, "delta base cache")?
        || !regular_dir_exists(&dir, "delta base version folder")?
    {
        return Ok(None);
    }
    let path = dir.join(asset);
    match hash_regular_file(&path, DeltaLimits::default().max_base_bytes, "delta base") {
        Ok((_, digest)) => Ok(Some(DeltaBase {
            path,
            sha256: encode_sha256_hex(&digest),
        })),
        Err(DeltaError::Io(e)) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn create_private_dir(dir: &Path) -> io::Result<()> {
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut mkdir = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        mkdir.mode(0o700);
    }
    mkdir.create(dir)?;
    goat2_host_kit::staging::make_staging_private(dir)
}

fn remove_entry(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
        // remove_dir_all removes links inside, it does not follow them.
        Ok(meta) if meta.is_dir() => crate::lock_retry::retry_io(|| fs::remove_dir_all(path)),
        Ok(_) => fs::remove_file(path),
    }
}

/// Moves `archive` (a verified copy on the same filesystem) into the cache as `version`'s base, then
/// removes every other entry. A crash part way leaves the old base, the new one or none.
pub(super) fn store(
    prefix: &Path,
    version: &str,
    asset: &str,
    archive: &Path,
) -> Result<(), String> {
    if !valid_version(version) {
        return Err("invalid version".into());
    }
    let root = prefix.join(DELTA_BASE_DIR);
    if !regular_dir_exists(&root, "delta base cache").map_err(|e| e.to_string())? {
        create_private_dir(&root)
            .map_err(|e| format!("cannot create the delta base cache: {e}"))?;
    }
    let incoming = root.join(format!(".incoming.{}", uuid::Uuid::new_v4().simple()));
    let target = root.join(version);
    let moved = create_private_dir(&incoming)
        .and_then(|()| crate::lock_retry::retry_io(|| fs::rename(archive, incoming.join(asset))))
        .and_then(|()| remove_entry(&target))
        .and_then(|()| crate::lock_retry::retry_io(|| fs::rename(&incoming, &target)));
    if let Err(e) = moved {
        let _ = remove_entry(&incoming);
        return Err(format!("cannot keep the delta base: {e}"));
    }
    for entry in fs::read_dir(&root)
        .map_err(|e| e.to_string())?
        .filter_map(Result::ok)
    {
        let path = entry.path();
        if path != target
            && let Err(e) = remove_entry(&path)
        {
            tracing::warn!(path = %path.display(), error = %e, "update: could not remove an old delta base");
        }
    }
    Ok(())
}
