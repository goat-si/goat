//! Strict path containment and snapshot directory copy/removal helpers for soft-delete recovery.

use std::path::{Component, Path, PathBuf};

use goat2_contracts::ThreadId;

use super::DELETED_THREADS_DIR;
use crate::api::{Reason, Refusal};

fn validate_snapshot_path_lexical(snapshot_dir: &str) -> Result<PathBuf, &'static str> {
    if snapshot_dir.trim().is_empty() {
        return Err("snapshot path cannot be empty");
    }
    let candidate = PathBuf::from(snapshot_dir);
    if !candidate.is_absolute() {
        return Err("snapshot path must be absolute");
    }
    if candidate
        .components()
        .any(|c| matches!(c, Component::ParentDir))
    {
        return Err("snapshot path must not contain '..' components");
    }
    Ok(candidate)
}

/// Enforces strict path containment: `snapshot_dir` must be an absolute path with no `..`
/// components that canonicalizes strictly inside `<data_dir>/deleted-threads/`.
pub fn validate_snapshot_dir(data_dir: &Path, snapshot_dir: &str) -> Result<PathBuf, String> {
    let candidate = validate_snapshot_path_lexical(snapshot_dir).map_err(str::to_owned)?;
    let base = data_dir.join(DELETED_THREADS_DIR);
    let real_base = std::fs::canonicalize(&base)
        .map_err(|err| format!("deleted-threads directory is unavailable: {err}"))?;
    let real_candidate = std::fs::canonicalize(&candidate)
        .map_err(|err| format!("snapshot directory is unavailable: {err}"))?;
    if !real_candidate.starts_with(&real_base) || real_candidate == real_base {
        return Err(format!(
            "snapshot path {} is outside {}",
            candidate.display(),
            base.display()
        ));
    }
    Ok(real_candidate)
}

pub fn remove_snapshot_checked(
    data_dir: &Path,
    snapshot_dir: &str,
    receipt_id: &str,
) -> Result<(), Refusal> {
    let candidate = validate_snapshot_path_lexical(snapshot_dir).map_err(|reason| {
        Refusal::new(
            Reason::NotAllowed,
            format!(
                "Recovery snapshot path for delete receipt \"{receipt_id}\" is invalid: {reason}"
            ),
        )
    })?;
    // Treat ONLY ErrorKind::NotFound as absence; permission or other metadata errors fail closed.
    match std::fs::symlink_metadata(&candidate) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(Refusal::new(
                    Reason::NotAllowed,
                    format!(
                        "Recovery snapshot path for delete receipt \"{receipt_id}\" is invalid: refusing symlink"
                    ),
                ));
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => {
            return Err(Refusal::new(
                Reason::Internal,
                format!("could not inspect recovery snapshot for \"{receipt_id}\": {err}"),
            ));
        }
    }
    let real_cand = validate_snapshot_dir(data_dir, snapshot_dir).map_err(|reason| {
        Refusal::new(
            Reason::NotAllowed,
            format!(
                "Recovery snapshot path for delete receipt \"{receipt_id}\" is invalid: {reason}"
            ),
        )
    })?;
    std::fs::remove_dir_all(&real_cand).map_err(|err| {
        Refusal::new(
            Reason::Internal,
            format!("could not remove recovery snapshot for \"{receipt_id}\": {err}"),
        )
    })?;
    match std::fs::symlink_metadata(&real_cand) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Ok(_) => Err(Refusal::new(
            Reason::Internal,
            format!("recovery snapshot for \"{receipt_id}\" still exists after removal"),
        )),
        Err(err) => Err(Refusal::new(
            Reason::Internal,
            format!("could not confirm removal of recovery snapshot for \"{receipt_id}\": {err}"),
        )),
    }
}

pub fn copy_dir_contained(root: &Path, src: &Path, dst: &Path) -> Result<(), (Reason, String)> {
    let real_src = std::fs::canonicalize(src).map_err(|err| {
        (
            Reason::Internal,
            format!("could not resolve {}: {err}", src.display()),
        )
    })?;
    if !real_src.starts_with(root) {
        return Err((
            Reason::NotAllowed,
            format!(
                "snapshot path {} escapes its snapshot directory",
                src.display()
            ),
        ));
    }
    std::fs::create_dir_all(dst).map_err(|err| {
        (
            Reason::Internal,
            format!(
                "could not create staging directory {}: {err}",
                dst.display()
            ),
        )
    })?;
    for entry in std::fs::read_dir(&real_src).map_err(|err| {
        (
            Reason::Internal,
            format!(
                "could not read snapshot directory {}: {err}",
                real_src.display()
            ),
        )
    })? {
        let entry = entry.map_err(|err| {
            (
                Reason::Internal,
                format!("could not read snapshot entry: {err}"),
            )
        })?;
        let path = entry.path();
        let meta = std::fs::symlink_metadata(&path).map_err(|err| {
            (
                Reason::Internal,
                format!("could not stat snapshot entry {}: {err}", path.display()),
            )
        })?;
        if meta.file_type().is_symlink() {
            return Err((
                Reason::NotAllowed,
                format!(
                    "refusing symlink {} inside recovery snapshot",
                    path.display()
                ),
            ));
        }
        let real_entry = std::fs::canonicalize(&path).map_err(|err| {
            (
                Reason::Internal,
                format!("could not resolve snapshot entry {}: {err}", path.display()),
            )
        })?;
        if !real_entry.starts_with(root) {
            return Err((
                Reason::NotAllowed,
                format!(
                    "snapshot entry {} escapes its snapshot directory",
                    path.display()
                ),
            ));
        }
        let target = dst.join(entry.file_name());
        if meta.file_type().is_dir() {
            copy_dir_contained(root, &real_entry, &target)?;
        } else if meta.file_type().is_file() {
            let mut src_file = std::fs::File::open(&real_entry).map_err(|err| {
                (
                    Reason::Internal,
                    format!("could not open snapshot file {}: {err}", path.display()),
                )
            })?;
            let mut dst_file = std::fs::File::create(&target).map_err(|err| {
                (
                    Reason::Internal,
                    format!("could not create staged file {}: {err}", target.display()),
                )
            })?;
            std::io::copy(&mut src_file, &mut dst_file).map_err(|err| {
                (
                    Reason::Internal,
                    format!("could not copy snapshot file {}: {err}", path.display()),
                )
            })?;
            dst_file.sync_all().map_err(|err| {
                (
                    Reason::Internal,
                    format!("could not sync staged file {}: {err}", target.display()),
                )
            })?;
        }
    }
    #[cfg(unix)]
    std::fs::File::open(dst)
        .and_then(|dir| dir.sync_all())
        .map_err(|err| {
            (
                Reason::Internal,
                format!("could not sync staging directory {}: {err}", dst.display()),
            )
        })?;
    Ok(())
}

pub fn copy_dir_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        let target = dst.join(entry.file_name());
        if file_type.is_dir() {
            copy_dir_recursive(&entry.path(), &target)?;
        } else if file_type.is_file() {
            std::fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

/// Copy `<data_dir>/threads/<id>` into `<snapshot_dir>/thread-files` for a soft-delete snapshot
/// while the store holds the thread's lock with no compaction running, so no compaction swap or
/// cold blob pack changes the folder halfway through the copy (a snapshot with a new hot log but
/// without its new segment would not restore). Only a folder the store does not hold (it cannot
/// compact it either), or a store with no such lock, is copied without it; any other error fails
/// the copy.
pub fn copy_thread_dir_held(
    store: &dyn crate::store::ThreadStore,
    id: &ThreadId,
    data_dir: &Path,
    snapshot_dir: &Path,
) -> std::io::Result<()> {
    let (src, dst) = (
        data_dir.join("threads").join(id.as_str()),
        snapshot_dir.join("thread-files"),
    );
    let (src, dst) = (src.as_path(), dst.as_path());
    if !src.is_dir() {
        return Ok(());
    }
    let mut copied = None;
    let held = store.with_thread_held(id, &mut |_| {
        copied = Some(copy_dir_recursive(src, dst));
    });
    match (held, copied) {
        (_, Some(result)) => result,
        (Err(crate::store::StoreError::ThreadMissing(_)), None) => copy_dir_recursive(src, dst),
        (Err(crate::store::StoreError::Io(e)), None)
            if e.kind() == std::io::ErrorKind::Unsupported =>
        {
            copy_dir_recursive(src, dst)
        }
        (Err(e), None) => Err(std::io::Error::other(format!(
            "the thread folder could not be held for its snapshot: {e}"
        ))),
        (Ok(()), None) => Ok(()),
    }
}

#[cfg(test)]
#[path = "snapshot_copy_tests.rs"]
mod snapshot_copy_tests;
