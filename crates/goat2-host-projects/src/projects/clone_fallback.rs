//! Non-Unix (Windows) staging container, publication, and cleanup for project clones.
//!
//! Creates a two-level private staging container (`.goat-clone-staging-<uuid>/work`) with an
//! exclusive open file handle on `.goat-clone-staging-<uuid>/.goat-clone-owner`. On Windows NTFS,
//! holding that open handle prevents any process from renaming or replacing the staging container
//! or any ancestor directory while held.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use goat2_contracts::ProjectCloneFailureReason as Reason;

use super::clone::{CloneError, PinnedFolder, check_destination, redact_url_credentials};
use super::clone_cleanup::CLONE_STAGING_PREFIX;
use super::clone_policy::{
    ClonePathPolicy, PinnedDestination, check_canonical_destination_against_policy,
    check_hard_denylist, path_is_strictly_within, validate_clone_path_with_policy_struct,
};

pub struct FallbackStagedClone {
    matched_root: PathBuf,
    parent_path: PathBuf,
    leaf_name: OsString,
    staging_root: PathBuf,
    staging_work: PathBuf,
    owner_file_path: PathBuf,
    owner_token: String,
    owner_lock: Option<std::fs::File>,
    #[cfg(windows)]
    work_lock: Option<std::fs::File>,
    existed_empty: bool,
}

impl FallbackStagedClone {
    pub fn remove_empty_staging(mut self) {
        #[cfg(windows)]
        let _ = self.work_lock.take();
        let _ = std::fs::remove_dir(&self.staging_work);
        let _ = self.owner_lock.take();
        let _ = std::fs::remove_file(&self.owner_file_path);
        let _ = std::fs::remove_dir(&self.staging_root);
    }

    fn verify_owned(&self, policy: &ClonePathPolicy) -> Result<PathBuf, CloneError> {
        if !no_symlink_components_from(&self.matched_root, &self.staging_root) {
            return Err(CloneError::unknown(
                "Refusing to operate on a clone staging directory with a symlinked ancestor.",
            )
            .with_reason(Reason::DestinationOutsideAllowedRoots));
        }
        let canon_root = std::fs::canonicalize(&self.matched_root)
            .map_err(|e| CloneError::unknown(redact_url_credentials(&e.to_string())))?;
        let canon_staging = std::fs::canonicalize(&self.staging_root)
            .map_err(|e| CloneError::unknown(redact_url_credentials(&e.to_string())))?;
        if canon_staging != self.staging_root
            || !path_is_strictly_within(&canon_staging, &canon_root, policy.insensitive)
        {
            return Err(CloneError::unknown(
                "Refusing to operate on a moved clone staging directory.",
            )
            .with_reason(Reason::DestinationOutsideAllowedRoots));
        }
        check_hard_denylist(&canon_staging, policy)?;
        let owner_meta = std::fs::symlink_metadata(&self.owner_file_path).map_err(|_| {
            CloneError::unknown("Refusing to operate on an unverified clone staging directory.")
        })?;
        if owner_meta.file_type().is_symlink() || !owner_meta.is_file() {
            return Err(CloneError::unknown(
                "Refusing to operate on a replaced clone staging directory.",
            ));
        }
        let token = std::fs::read_to_string(&self.owner_file_path).map_err(|_| {
            CloneError::unknown("Refusing to operate on an unreadable clone staging marker.")
        })?;
        if token != self.owner_token {
            return Err(CloneError::unknown(
                "Refusing to operate on a clone staging directory owned by another process.",
            ));
        }
        Ok(canon_staging)
    }

    pub fn verify_publish_path(&self, policy: &ClonePathPolicy) -> Result<PathBuf, CloneError> {
        self.verify_owned(policy)?;
        let raw_dest = self.parent_path.join(&self.leaf_name);
        let raw_str = raw_dest
            .to_str()
            .ok_or_else(|| CloneError::unknown("Invalid destination."))?;
        validate_clone_path_with_policy_struct(raw_str, policy)
    }

    pub fn publish(
        &mut self,
        policy: &ClonePathPolicy,
        expected_publish_path: Option<&Path>,
    ) -> Result<PathBuf, CloneError> {
        let publish_path = self.verify_publish_path(policy)?;
        if let Some(expected) = expected_publish_path
            && publish_path != expected
        {
            return Err(CloneError::unknown(
                "Clone destination parent moved during publication; existing contents were left untouched.",
            )
            .with_reason(Reason::DestinationOutsideAllowedRoots));
        }
        let redacted_dest = redact_url_credentials(&publish_path.display().to_string());

        let work_meta = std::fs::symlink_metadata(&self.staging_work).map_err(|e| {
            CloneError::unknown(redact_url_credentials(&format!(
                "Could not inspect staging directory: {e}"
            )))
        })?;
        if work_meta.file_type().is_symlink() || !work_meta.is_dir() {
            return Err(CloneError::unknown(
                "Refusing to publish a replaced clone staging directory.",
            ));
        }

        let mut removed_empty_dest = false;
        if self.existed_empty {
            match std::fs::symlink_metadata(&publish_path) {
                Ok(meta) if meta.file_type().is_symlink() => {
                    return Err(CloneError::unknown(format!(
                        "Refusing to publish clone into symlink at {redacted_dest}; existing entry was left untouched."
                    ))
                    .with_reason(Reason::DestinationOutsideAllowedRoots));
                }
                Ok(meta) if !meta.is_dir() => {
                    return Err(CloneError::unknown(format!(
                        "Destination {redacted_dest} is no longer a directory; existing file was left untouched."
                    ))
                    .with_reason(Reason::DestinationNotDirectory));
                }
                Ok(_) => {
                    if let Err(err) = std::fs::remove_dir(&publish_path) {
                        return Err(CloneError::unknown(format!(
                            "Destination {redacted_dest} is no longer empty ({err}); existing files were left untouched."
                        ))
                        .with_reason(Reason::DestinationNotEmpty));
                    }
                    removed_empty_dest = true;
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => {
                    return Err(CloneError::unknown(redact_url_credentials(&format!(
                        "Could not inspect destination {redacted_dest}: {err}"
                    ))));
                }
            }
        } else if let Ok(meta) = std::fs::symlink_metadata(&publish_path) {
            if meta.file_type().is_symlink() {
                return Err(CloneError::unknown(format!(
                    "Refusing to publish clone into symlink at {redacted_dest}; existing entry was left untouched."
                ))
                .with_reason(Reason::DestinationOutsideAllowedRoots));
            }
            if !meta.is_dir() {
                return Err(CloneError::unknown(format!(
                    "Destination {redacted_dest} is not a directory; existing file was left untouched."
                ))
                .with_reason(Reason::DestinationNotDirectory));
            }
            return Err(CloneError::unknown(format!(
                "Destination {redacted_dest} was created concurrently while cloning; existing contents were left untouched."
            ))
            .with_reason(Reason::DestinationNotEmpty));
        }

        // Write an ephemeral 128-bit verification marker inside `staging_work` WHILE `work_lock`
        // is still held so we can prove post-rename that `publish_path` is our exact staged
        // directory and NOT a concurrently substituted directory or reparse point.
        let verify_name = format!(".goat-publish-verify-{}", uuid::Uuid::new_v4().simple());
        let verify_token = uuid::Uuid::new_v4().simple().to_string();
        let staged_verify_path = self.staging_work.join(&verify_name);
        if let Err(err) = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&staged_verify_path)
            .and_then(|mut f| {
                use std::io::Write;
                f.write_all(verify_token.as_bytes())
            })
        {
            if removed_empty_dest {
                let _ = std::fs::create_dir(&publish_path);
            }
            return Err(CloneError::unknown(redact_url_credentials(&format!(
                "Could not prepare publish verification marker ({err}); existing contents were left untouched."
            ))));
        }

        #[cfg(windows)]
        let _ = self.work_lock.take();
        if let Err(err) = std::fs::rename(&self.staging_work, &publish_path) {
            let restore_note = if removed_empty_dest {
                match std::fs::create_dir(&publish_path) {
                    Ok(()) => String::new(),
                    Err(restore_err) => {
                        format!("; could not restore empty destination ({restore_err})")
                    }
                }
            } else {
                String::new()
            };
            return Err(CloneError::unknown(redact_url_credentials(&format!(
                "Could not publish clone to {redacted_dest} ({err}){restore_note}; existing contents were left untouched."
            )))
            .with_reason(Reason::DestinationNotEmpty));
        }

        // Post-rename verification: confirm `publish_path` is a real directory (never a reparse
        // point/symlink) containing our exact ephemeral publish verification token, then remove
        // the marker and re-verify canonical policy before registration proceeds.
        let post_meta = std::fs::symlink_metadata(&publish_path).map_err(|_| {
            CloneError::unknown(format!(
                "Refusing to register an unverifiable clone destination at {redacted_dest}."
            ))
            .with_reason(Reason::DestinationOutsideAllowedRoots)
        })?;
        if post_meta.file_type().is_symlink() || !post_meta.is_dir() {
            return Err(CloneError::unknown(format!(
                "Refusing to register a replaced clone destination at {redacted_dest}."
            ))
            .with_reason(Reason::DestinationOutsideAllowedRoots));
        }
        let published_verify_path = publish_path.join(&verify_name);
        let verify_meta = std::fs::symlink_metadata(&published_verify_path).map_err(|_| {
            CloneError::unknown(format!(
                "Refusing to register a substituted clone destination at {redacted_dest}."
            ))
            .with_reason(Reason::DestinationOutsideAllowedRoots)
        })?;
        if verify_meta.file_type().is_symlink() || !verify_meta.is_file() {
            return Err(CloneError::unknown(format!(
                "Refusing to register a substituted clone destination at {redacted_dest}."
            ))
            .with_reason(Reason::DestinationOutsideAllowedRoots));
        }
        let observed_token = std::fs::read_to_string(&published_verify_path).map_err(|_| {
            CloneError::unknown(format!(
                "Refusing to register an unreadable clone destination at {redacted_dest}."
            ))
            .with_reason(Reason::DestinationOutsideAllowedRoots)
        })?;
        if observed_token != verify_token {
            return Err(CloneError::unknown(format!(
                "Refusing to register a substituted clone destination at {redacted_dest}."
            ))
            .with_reason(Reason::DestinationOutsideAllowedRoots));
        }
        let _ = std::fs::remove_file(&published_verify_path);
        let post_canon = std::fs::canonicalize(&publish_path).map_err(|_| {
            CloneError::unknown(format!(
                "Refusing to register a moved clone destination at {redacted_dest}."
            ))
            .with_reason(Reason::DestinationOutsideAllowedRoots)
        })?;
        if post_canon != publish_path {
            return Err(CloneError::unknown(format!(
                "Refusing to register a moved clone destination at {redacted_dest}."
            ))
            .with_reason(Reason::DestinationOutsideAllowedRoots));
        }
        check_canonical_destination_against_policy(&post_canon, policy)?;

        let _ = self.owner_lock.take();
        let _ = std::fs::remove_file(&self.owner_file_path);
        let _ = std::fs::remove_dir(&self.staging_root);
        Ok(post_canon)
    }

    pub fn discard(
        mut self,
        policy: &ClonePathPolicy,
        dest_display_path: &Path,
    ) -> Result<(), CloneError> {
        let redacted_staging = redact_url_credentials(&self.staging_root.display().to_string());
        let leftover_error = |why: &str| {
            let notice = redact_url_credentials(&format!(
                "Partial clone left on disk at {redacted_staging} ({why})."
            ));
            CloneError::new(notice.clone())
                .with_reason(Reason::DestinationNotEmpty)
                .with_leftover_notice(notice)
        };

        let dest = self.parent_path.join(&self.leaf_name);
        let raw_str = dest
            .to_str()
            .ok_or_else(|| leftover_error("invalid destination path"))?;
        if let Err(err) = validate_clone_path_with_policy_struct(raw_str, policy) {
            return Err(leftover_error(&err.detail).with_reason(err.reason));
        }
        if let Err(err) = self.verify_owned(policy) {
            return Err(leftover_error(&err.detail).with_reason(err.reason));
        }

        // If `work_lock` was already released (e.g., for an attempted publish whose rename failed),
        // we no longer have continuous Windows kernel ownership of `staging_work`; refuse to
        // recursively delete it and report the leftover path instead.
        #[cfg(windows)]
        if self.work_lock.is_none() {
            return Err(leftover_error(
                "staging work directory lock was released during publish; leaving staging intact",
            ));
        }

        for attempt in 0..5 {
            match std::fs::symlink_metadata(&self.staging_work) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
                Ok(meta) if meta.file_type().is_symlink() || !meta.is_dir() => {
                    return Err(leftover_error(
                        "refusing to remove a replaced clone staging directory",
                    ));
                }
                Ok(_) => match remove_staging_contents_fallback(
                    &self.staging_root,
                    &self.staging_work,
                    0,
                ) {
                    Ok(()) => {
                        #[cfg(windows)]
                        let _ = self.work_lock.take();
                        // Once `work_lock` is released, NEVER retry recursive deletion of
                        // `staging_work`: if `remove_dir` fails, immediately fail safe with a
                        // leftover notice instead of looping back into an unlocked directory.
                        match std::fs::remove_dir(&self.staging_work) {
                            Ok(()) => break,
                            Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
                            Err(e) => return Err(leftover_error(&e.to_string())),
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
                    Err(e) if attempt == 4 => return Err(leftover_error(&e.to_string())),
                    Err(_) => std::thread::sleep(Duration::from_millis(100)),
                },
                Err(e) if attempt == 4 => return Err(leftover_error(&e.to_string())),
                Err(_) => std::thread::sleep(Duration::from_millis(100)),
            }
        }

        let _ = self.owner_lock.take();
        let _ = std::fs::remove_file(&self.owner_file_path);
        match std::fs::remove_dir(&self.staging_root) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(leftover_error(&e.to_string())),
        }
        #[cfg(test)]
        super::clone_race_tests::pause_at(dest_display_path, "cleanup");
        let _ = dest_display_path;
        Ok(())
    }
}

pub(super) fn open_pinned_destination_fallback(
    destination: &Path,
    matched_root: &Path,
    policy: &ClonePathPolicy,
) -> Result<PinnedDestination, CloneError> {
    let existed_empty = check_destination(destination)?;
    let parent = destination
        .parent()
        .ok_or_else(|| CloneError::new("Choose a destination path before cloning."))?;
    let leaf_name = destination
        .file_name()
        .ok_or_else(|| CloneError::new("Choose a destination path before cloning."))?
        .to_os_string();
    std::fs::create_dir_all(parent).map_err(|e| CloneError::new(e.to_string()))?;
    let real_parent = std::fs::canonicalize(parent).map_err(|e| CloneError::new(e.to_string()))?;
    let real_dest = real_parent.join(&leaf_name);
    if !path_is_strictly_within(&real_dest, matched_root, policy.insensitive) {
        return Err(
            CloneError::new("Clone destination escaped the allowed root.")
                .with_reason(Reason::DestinationOutsideAllowedRoots),
        );
    }
    check_canonical_destination_against_policy(&real_dest, policy)?;

    let staging_name = format!("{CLONE_STAGING_PREFIX}{}", uuid::Uuid::new_v4().simple());
    let staging_root = real_parent.join(staging_name);
    std::fs::create_dir(&staging_root).map_err(|e| CloneError::new(e.to_string()))?;
    let staging_root = std::fs::canonicalize(&staging_root).map_err(|e| {
        let _ = std::fs::remove_dir(&staging_root);
        CloneError::new(e.to_string())
    })?;
    let owner_token = uuid::Uuid::new_v4().simple().to_string();
    let owner_file_path = staging_root.join(".goat-clone-owner");
    let owner_lock = create_owner_lock_file(&owner_file_path, &owner_token).map_err(|e| {
        let _ = std::fs::remove_file(&owner_file_path);
        let _ = std::fs::remove_dir(&staging_root);
        CloneError::new(e.to_string())
    })?;
    let staging_work = staging_root.join("work");
    if let Err(e) = std::fs::create_dir(&staging_work) {
        drop(owner_lock);
        let _ = std::fs::remove_file(&owner_file_path);
        let _ = std::fs::remove_dir(&staging_root);
        return Err(CloneError::new(e.to_string()));
    }
    // match, not map_err: a closure that drops the locks would move them, and both are kept below.
    #[cfg(windows)]
    let work_lock = match lock_windows_staging_dir(&staging_work) {
        Ok(lock) => lock,
        Err(e) => {
            let _ = std::fs::remove_dir(&staging_work);
            drop(owner_lock);
            let _ = std::fs::remove_file(&owner_file_path);
            let _ = std::fs::remove_dir(&staging_root);
            return Err(CloneError::new(e.to_string()));
        }
    };
    let folder = match PinnedFolder::open(&staging_work) {
        Ok((folder, _)) => folder,
        Err(e) => {
            #[cfg(windows)]
            drop(work_lock);
            let _ = std::fs::remove_dir(&staging_work);
            drop(owner_lock);
            let _ = std::fs::remove_file(&owner_file_path);
            let _ = std::fs::remove_dir(&staging_root);
            return Err(CloneError::new(e.to_string()));
        }
    };

    Ok(PinnedDestination {
        folder,
        id: None,
        real_path: real_dest.clone(),
        created: !existed_empty,
        staged: super::clone_cleanup::StagedCloneHandle::new_fallback(
            FallbackStagedClone {
                matched_root: matched_root.to_path_buf(),
                parent_path: real_parent,
                leaf_name,
                staging_root,
                staging_work,
                owner_file_path,
                owner_token,
                owner_lock: Some(owner_lock),
                #[cfg(windows)]
                work_lock: Some(work_lock),
                existed_empty,
            },
            real_dest,
        ),
    })
}

fn create_owner_lock_file(path: &Path, token: &str) -> std::io::Result<std::fs::File> {
    use std::io::Write;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).read(true).create_new(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Allow shared read for our own marker verification while denying write/delete/rename.
        opts.share_mode(1); // FILE_SHARE_READ
    }
    let mut file = opts.open(path)?;
    file.write_all(token.as_bytes())?;
    file.sync_data()?;
    Ok(file)
}

fn no_symlink_components_from(root: &Path, target: &Path) -> bool {
    let Ok(rel) = target.strip_prefix(root) else {
        return false;
    };
    let mut cur = root.to_path_buf();
    for comp in rel.components() {
        cur.push(comp.as_os_str());
        if std::fs::symlink_metadata(&cur)
            .ok()
            .is_none_or(|m| m.file_type().is_symlink())
        {
            return false;
        }
    }
    true
}

#[cfg(windows)]
fn lock_windows_staging_dir(dir: &Path) -> std::io::Result<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_SHARE_READ: u32 = 1;
    const FILE_SHARE_WRITE: u32 = 2;
    // Open the directory without following reparse points and without `FILE_SHARE_DELETE`,
    // allowing git and cleanup to create/remove entries inside while preventing any process from
    // renaming or replacing the directory itself until this handle is released.
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(dir)
}

fn remove_staging_contents_fallback(
    staging_root: &Path,
    dir: &Path,
    depth: usize,
) -> std::io::Result<()> {
    const MAX_DEPTH: usize = 128;
    if depth > MAX_DEPTH {
        return Err(std::io::Error::other(
            "Clone cleanup exceeded maximum directory nesting depth.",
        ));
    }
    if !no_symlink_components_from(staging_root, dir) {
        return Err(std::io::Error::other(
            "Refusing to traverse a symlinked staging descendant.",
        ));
    }
    let canon = std::fs::canonicalize(dir)?;
    if !canon.starts_with(staging_root) {
        return Err(std::io::Error::other(
            "Refusing to traverse a directory outside staging root.",
        ));
    }
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let em = match std::fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        if em.file_type().is_symlink() {
            let _ = std::fs::remove_file(&path).or_else(|_| std::fs::remove_dir(&path));
        } else if em.is_dir() {
            #[cfg(windows)]
            let child_lock = lock_windows_staging_dir(&path)?;
            // Re-verify after acquiring the Windows directory lock (cannot be swapped while held).
            let post_meta = std::fs::symlink_metadata(&path)?;
            if post_meta.file_type().is_symlink() || !post_meta.is_dir() {
                return Err(std::io::Error::other(
                    "Refusing to follow substituted symlink during staging cleanup.",
                ));
            }
            remove_staging_contents_fallback(staging_root, &path, depth + 1)?;
            #[cfg(windows)]
            drop(child_lock);
            std::fs::remove_dir(&path)?;
        } else {
            if em.permissions().readonly() {
                let mut perms = em.permissions();
                // discipline-allow: suppression-reason clears the Windows read-only attribute so the entry can be deleted
                #[allow(clippy::permissions_set_readonly_false)]
                perms.set_readonly(false);
                let _ = std::fs::set_permissions(&path, perms);
            }
            std::fs::remove_file(&path)?;
        }
    }
    Ok(())
}
