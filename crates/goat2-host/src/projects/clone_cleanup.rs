//! Private staging directory, atomic publish, and fd-anchored cleanup for project clones.
//!
//! Production clones never run `git clone` directly inside the user-visible destination folder:
//! instead, `git` runs inside a private sibling staging directory (`.goat-clone-staging-<uuid>`,
//! mode `0o700` on Unix) created relative to the pinned parent descriptor.
//!
//! - On `git` failure, timeout, cancellation, or pre-publish abort, cleanup verifies the staging
//!   directory is still at its private staging name inside the pinned parent, strictly inside the
//!   allowed root, and outside the hard denylist BEFORE deleting a single byte inside it, then
//!   unlinks the staging directory with plain `unlinkat(parent_fd, staging_name, AT_REMOVEDIR)`
//!   (never modifying the user's parent directory permissions).
//! - On `git` success, the staging directory is published into the destination atomically via
//!   `renameat2(RENAME_NOREPLACE)` (Linux) / `renameatx_np(RENAME_EXCL)` (macOS) when the
//!   destination did not exist, or `renameat` after identity verification when the destination
//!   pre-existed as an empty directory. Immediately after rename, post-rename verification confirms
//!   the destination entry still matches our pinned `staging_id` directory inode and realpath
//!   before registration proceeds.

use std::path::{Path, PathBuf};

use goat2_contracts::ProjectCloneFailureReason as Reason;

use super::clone::{CloneError, FolderId, redact_url_credentials};
use super::clone_policy::ClonePathPolicy;
#[cfg(unix)]
use super::clone_unix_fd::{
    lstat_at, real_path_of_fd, remove_dir_contents_at, rename_noreplace_at,
    rollback_empty_created_leaf_unix, stat_at_nofollow, unlink_at, verify_fd_strictly_within_root,
};

#[cfg(unix)]
use std::ffi::{OsStr, OsString};
#[cfg(unix)]
use std::os::fd::{AsRawFd, OwnedFd};

/// Prefix for private sibling staging directories created inside the destination's parent folder.
pub(crate) const CLONE_STAGING_PREFIX: &str = ".goat-clone-staging-";

/// Combine an error message with a leftover-path notice so the redacted leftover notice is never
/// pushed past `max_chars` by long Git stderr.
pub(crate) fn format_error_with_leftover(base: &str, leftover: &str, max_chars: usize) -> String {
    let base = redact_url_credentials(base.trim());
    let leftover = redact_url_credentials(leftover.trim());
    if leftover.is_empty() {
        return clamp_chars(&base, max_chars);
    }
    if base.is_empty() {
        return clamp_leftover_notice(&leftover, max_chars);
    }
    let base_len = base.chars().count();
    let leftover_len = leftover.chars().count();
    if base_len + 1 + leftover_len <= max_chars {
        return format!("{base} {leftover}");
    }
    if leftover_len + 5 <= max_chars {
        let base_budget = max_chars - leftover_len - 1;
        let clipped_base = clamp_chars(&base, base_budget);
        return format!("{clipped_base} {leftover}");
    }
    clamp_leftover_notice(&leftover, max_chars)
}

fn clamp_chars(text: &str, max_chars: usize) -> String {
    let total = text.chars().count();
    if total <= max_chars {
        return text.to_owned();
    }
    if max_chars <= 3 {
        return text.chars().take(max_chars).collect();
    }
    let mut out: String = text.chars().take(max_chars - 3).collect();
    out.push_str("...");
    out
}

/// Clamp a leftover-path notice while preserving the identifying path tail within `max_chars`.
pub(crate) fn clamp_leftover_notice(notice: &str, max_chars: usize) -> String {
    let notice = redact_url_credentials(notice.trim());
    let total = notice.chars().count();
    if total <= max_chars {
        return notice;
    }
    const PREFIX: &str = "Partial clone left on disk at ...";
    let prefix_len = PREFIX.chars().count();
    if max_chars <= prefix_len + 4 {
        return clamp_chars(&notice, max_chars);
    }
    let tail_budget = max_chars - prefix_len;
    let tail: String = notice
        .chars()
        .skip(total.saturating_sub(tail_budget))
        .collect();
    format!("{PREFIX}{tail}")
}

/// Clamp a leftover-path notice by UTF-8 **bytes** (not Unicode scalar count) while preserving
/// the identifying path tail, so multibyte paths survive byte-capped MCP compaction
/// (`outbound::preserved_error`, 256 bytes).
pub(crate) fn clamp_leftover_notice_bytes(notice: &str, max_bytes: usize) -> String {
    let notice = redact_url_credentials(notice.trim());
    if notice.len() <= max_bytes {
        return notice;
    }
    const PREFIX: &str = "Partial clone left on disk at ...";
    if max_bytes <= PREFIX.len() + 4 {
        let mut end = max_bytes.min(notice.len());
        while end > 0 && !notice.is_char_boundary(end) {
            end -= 1;
        }
        return notice[..end].to_owned();
    }
    let tail_budget = max_bytes - PREFIX.len();
    let mut start = notice.len().saturating_sub(tail_budget);
    while start < notice.len() && !notice.is_char_boundary(start) {
        start += 1;
    }
    format!("{PREFIX}{}", &notice[start..])
}

/// Pinned handle owning a clone's private sibling staging directory until it is either atomically
/// published into the destination or discarded on failure/abort.
pub(crate) struct StagedCloneHandle {
    #[cfg(unix)]
    root_fd: OwnedFd,
    #[cfg(unix)]
    root_id: FolderId,
    #[cfg(unix)]
    parent_fd: OwnedFd,
    #[cfg(unix)]
    parent_id: FolderId,
    #[cfg(unix)]
    leaf_name: OsString,
    #[cfg(unix)]
    staging_name: OsString,
    #[cfg(unix)]
    staging_fd: OwnedFd,
    #[cfg(unix)]
    staging_id: FolderId,
    #[cfg(unix)]
    existing_dest_id: Option<FolderId>,
    #[cfg(unix)]
    publish_mode: libc::mode_t,
    #[cfg(unix)]
    existed_empty: bool,
    #[cfg(not(unix))]
    fallback: super::clone_fallback::FallbackStagedClone,
    dest_display_path: PathBuf,
    published: bool,
}

#[cfg(unix)]
pub(crate) struct UnixStagedCloneInit {
    pub root_fd: OwnedFd,
    pub root_id: FolderId,
    pub parent_fd: OwnedFd,
    pub parent_id: FolderId,
    pub leaf_name: OsString,
    pub staging_name: OsString,
    pub staging_fd: OwnedFd,
    pub staging_id: FolderId,
    pub existed_empty: bool,
    pub existing_dest_id: Option<FolderId>,
    pub publish_mode: libc::mode_t,
    pub dest_display_path: PathBuf,
}

impl StagedCloneHandle {
    #[cfg(unix)]
    pub(crate) fn new_unix(init: UnixStagedCloneInit) -> Self {
        Self {
            root_fd: init.root_fd,
            root_id: init.root_id,
            parent_fd: init.parent_fd,
            parent_id: init.parent_id,
            leaf_name: init.leaf_name,
            staging_name: init.staging_name,
            staging_fd: init.staging_fd,
            staging_id: init.staging_id,
            existing_dest_id: init.existing_dest_id,
            publish_mode: init.publish_mode,
            existed_empty: init.existed_empty,
            dest_display_path: init.dest_display_path,
            published: false,
        }
    }

    #[cfg(not(unix))]
    pub(crate) fn new_fallback(
        fallback: super::clone_fallback::FallbackStagedClone,
        dest_display_path: PathBuf,
    ) -> Self {
        Self {
            fallback,
            dest_display_path,
            published: false,
        }
    }

    pub(crate) fn is_published(&self) -> bool {
        self.published
    }

    pub(crate) fn dest_display_path(&self) -> &Path {
        &self.dest_display_path
    }

    #[cfg(all(test, unix))]
    pub(crate) fn staging_path_for_test(&self) -> PathBuf {
        real_path_of_fd(&self.staging_fd).unwrap_or_else(|_| {
            self.dest_display_path
                .parent()
                .unwrap_or_else(|| Path::new("/"))
                .join(&self.staging_name)
        })
    }

    /// Best-effort rollback of the empty staging directory we just created (e.g., if a concurrent
    /// claim collision is detected right after opening). Never touches `destination`.
    pub(crate) fn remove_empty_staging(mut self) {
        if self.published {
            return;
        }
        #[cfg(unix)]
        {
            let _ = &mut self;
            rollback_empty_created_leaf_unix(
                &self.parent_fd,
                &self.staging_name,
                Some(self.staging_id),
            );
        }
        #[cfg(not(unix))]
        {
            self.fallback.remove_empty_staging();
        }
    }

    /// Verify the staging handle and resolve the exact current canonical destination path that
    /// publication will target (used by `Projects::create_with_publish` to check conflicts at the
    /// live path BEFORE publishing).
    pub(crate) fn verify_publish_path(
        &self,
        policy: &ClonePathPolicy,
    ) -> Result<PathBuf, CloneError> {
        if self.published {
            return Ok(self.dest_display_path.clone());
        }
        #[cfg(unix)]
        {
            self.verify_publish_path_unix(policy)
        }
        #[cfg(not(unix))]
        {
            self.fallback.verify_publish_path(policy)
        }
    }

    /// Atomically publish the completed clone from the private sibling staging directory into the
    /// destination path without overwriting any concurrently created file, symlink, or non-empty
    /// directory. On failure, `self.published` remains `false` so the caller discards only the
    /// private staging directory while leaving the destination completely untouched.
    pub(crate) fn publish(&mut self, policy: &ClonePathPolicy) -> Result<PathBuf, CloneError> {
        self.publish_at(policy, None)
    }

    /// Atomically publish, additionally requiring the live destination path to match
    /// `expected_publish_path` when supplied (closing parent-rename races between project conflict
    /// planning and publication).
    pub(crate) fn publish_at(
        &mut self,
        policy: &ClonePathPolicy,
        expected_publish_path: Option<&Path>,
    ) -> Result<PathBuf, CloneError> {
        if self.published {
            return Ok(self.dest_display_path.clone());
        }
        #[cfg(test)]
        super::clone_race_tests::pause_at(&self.dest_display_path, "before_publish");
        #[cfg(unix)]
        {
            self.publish_unix(policy, expected_publish_path)
        }
        #[cfg(not(unix))]
        {
            let published_path = self.fallback.publish(policy, expected_publish_path)?;
            self.published = true;
            self.dest_display_path = published_path.clone();
            Ok(published_path)
        }
    }

    /// Discard ONLY our private staging directory strictly through pinned handles.
    /// Never modifies or deletes any file in the user-visible destination folder.
    pub(crate) fn discard(self, policy: &ClonePathPolicy) -> Result<(), CloneError> {
        if self.published {
            return Ok(());
        }
        #[cfg(unix)]
        {
            self.discard_unix(policy)
        }
        #[cfg(not(unix))]
        {
            self.fallback.discard(policy, &self.dest_display_path)
        }
    }

    #[cfg(unix)]
    fn verify_publish_path_unix(&self, policy: &ClonePathPolicy) -> Result<PathBuf, CloneError> {
        use super::clone_policy::{
            check_canonical_destination_against_policy, check_hard_denylist,
            path_is_strictly_within,
        };
        use crate::files::anchored::identity_of;

        let current_staging_id = identity_of(&self.staging_fd)
            .map_err(|e| CloneError::unknown(redact_url_credentials(&e.to_string())))?;
        if current_staging_id != self.staging_id {
            return Err(CloneError::unknown(
                "Refusing to publish a replaced clone staging directory.",
            ));
        }
        match stat_at_nofollow(&self.parent_fd, &self.staging_name) {
            Ok((found_id, true)) if found_id == self.staging_id => {}
            _ => {
                return Err(CloneError::unknown(
                    "Refusing to publish a replaced clone staging directory.",
                ));
            }
        }
        if self.parent_id != self.root_id {
            match verify_fd_strictly_within_root(&self.parent_fd, self.parent_id, self.root_id) {
                Ok(true) => {}
                Ok(false) => {
                    return Err(CloneError::unknown(
                        "Pinned clone destination escaped the allowed root.",
                    )
                    .with_reason(Reason::DestinationOutsideAllowedRoots));
                }
                Err(e) => {
                    return Err(CloneError::unknown(redact_url_credentials(&e.to_string())));
                }
            }
        }
        match verify_fd_strictly_within_root(&self.staging_fd, self.staging_id, self.root_id) {
            Ok(true) => {}
            Ok(false) => {
                return Err(CloneError::unknown(
                    "Pinned clone staging directory escaped the allowed root.",
                )
                .with_reason(Reason::DestinationOutsideAllowedRoots));
            }
            Err(e) => {
                return Err(CloneError::unknown(redact_url_credentials(&e.to_string())));
            }
        }
        let current_root_path = real_path_of_fd(&self.root_fd).map_err(|e| {
            CloneError::unknown(redact_url_credentials(&format!(
                "Could not verify pinned root path: {e}"
            )))
        })?;
        let current_parent_path = real_path_of_fd(&self.parent_fd).map_err(|e| {
            CloneError::unknown(redact_url_credentials(&format!(
                "Could not verify pinned destination parent path: {e}"
            )))
        })?;
        let current_staging_path = real_path_of_fd(&self.staging_fd).map_err(|e| {
            CloneError::unknown(redact_url_credentials(&format!(
                "Could not verify pinned staging path: {e}"
            )))
        })?;
        if current_staging_path != current_parent_path.join(&self.staging_name) {
            return Err(CloneError::unknown(
                "Refusing to publish a moved clone staging directory.",
            ));
        }
        if current_parent_path != current_root_path
            && !path_is_strictly_within(
                &current_parent_path,
                &current_root_path,
                policy.insensitive,
            )
        {
            return Err(CloneError::unknown(
                "Pinned clone destination is outside the allowed root.",
            )
            .with_reason(Reason::DestinationOutsideAllowedRoots));
        }
        check_hard_denylist(&current_staging_path, policy)?;
        let publish_path = current_parent_path.join(&self.leaf_name);
        check_canonical_destination_against_policy(&publish_path, policy)?;
        Ok(publish_path)
    }

    #[cfg(unix)]
    fn publish_unix(
        &mut self,
        policy: &ClonePathPolicy,
        expected_publish_path: Option<&Path>,
    ) -> Result<PathBuf, CloneError> {
        use super::clone_policy::check_canonical_destination_against_policy;
        use crate::files::anchored::rename_at;

        let publish_path = self.verify_publish_path_unix(policy)?;
        if let Some(expected) = expected_publish_path
            && publish_path != expected
        {
            return Err(CloneError::unknown(
                "Clone destination parent moved during publication; existing contents were left untouched.",
            )
            .with_reason(Reason::DestinationOutsideAllowedRoots));
        }
        let redacted_dest = redact_url_credentials(&publish_path.display().to_string());

        // Restore normal directory permissions on the staged folder right before publishing.
        let _ = unsafe { libc::fchmod(self.staging_fd.as_raw_fd(), self.publish_mode) };

        if !self.existed_empty {
            if let Err(err) =
                rename_noreplace_at(&self.parent_fd, &self.staging_name, &self.leaf_name)
            {
                return Err(classify_publish_conflict_unix(
                    &self.parent_fd,
                    &self.leaf_name,
                    &redacted_dest,
                    err,
                ));
            }
        } else {
            // Destination pre-existed as an empty directory: confirm it is still the same directory
            // (never a symlink or file) before calling POSIX `renameat`, which atomically refuses
            // with `ENOTEMPTY`/`EEXIST` if any stray file appeared or `ENOTDIR` if replaced by a
            // non-dir.
            match lstat_at(&self.parent_fd, &self.leaf_name) {
                Ok(st) if st.is_symlink => {
                    return Err(CloneError::unknown(format!(
                        "Refusing to publish clone into symlink at {redacted_dest}; existing entry was left untouched."
                    ))
                    .with_reason(Reason::DestinationOutsideAllowedRoots));
                }
                Ok(st) if !st.is_dir => {
                    return Err(CloneError::unknown(format!(
                        "Destination {redacted_dest} is no longer a directory; existing file was left untouched."
                    ))
                    .with_reason(Reason::DestinationNotDirectory));
                }
                Ok(st) if Some(st.id) != self.existing_dest_id => {
                    return Err(CloneError::unknown(format!(
                        "Destination {redacted_dest} was replaced while cloning; existing contents were left untouched."
                    ))
                    .with_reason(Reason::DestinationNotEmpty));
                }
                Ok(_) => {
                    if let Err(err) =
                        rename_at(&self.parent_fd, &self.staging_name, &self.leaf_name)
                    {
                        return Err(classify_publish_conflict_unix(
                            &self.parent_fd,
                            &self.leaf_name,
                            &redacted_dest,
                            err,
                        ));
                    }
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    // Pre-existing empty directory was removed while cloning: publish exclusively
                    // so we still never overwrite a concurrently recreated entry.
                    if let Err(e) =
                        rename_noreplace_at(&self.parent_fd, &self.staging_name, &self.leaf_name)
                    {
                        return Err(classify_publish_conflict_unix(
                            &self.parent_fd,
                            &self.leaf_name,
                            &redacted_dest,
                            e,
                        ));
                    }
                }
                Err(err) => {
                    return Err(CloneError::unknown(redact_url_credentials(&format!(
                        "Could not inspect destination {redacted_dest}: {err}"
                    ))));
                }
            }
        }

        // Post-rename verification: confirm the entry now at `leaf_name` is a real directory
        // matching our pinned `staging_id` and its kernel realpath matches `publish_path` and
        // still satisfies policy (blocks registering a substituted symlink source).
        match stat_at_nofollow(&self.parent_fd, &self.leaf_name) {
            Ok((found_id, true)) if found_id == self.staging_id => {}
            _ => {
                return Err(CloneError::unknown(format!(
                    "Refusing to register a replaced clone destination at {redacted_dest}."
                ))
                .with_reason(Reason::DestinationOutsideAllowedRoots));
            }
        }
        let post_real_path = real_path_of_fd(&self.staging_fd).map_err(|e| {
            CloneError::unknown(redact_url_credentials(&format!(
                "Could not verify published clone destination: {e}"
            )))
        })?;
        if post_real_path != publish_path {
            return Err(CloneError::unknown(format!(
                "Refusing to register a moved clone destination at {redacted_dest}."
            ))
            .with_reason(Reason::DestinationOutsideAllowedRoots));
        }
        check_canonical_destination_against_policy(&post_real_path, policy)?;

        self.published = true;
        self.dest_display_path = post_real_path.clone();
        Ok(post_real_path)
    }

    #[cfg(unix)]
    fn discard_unix(self, policy: &ClonePathPolicy) -> Result<(), CloneError> {
        use super::clone_policy::{
            check_canonical_destination_against_policy, check_hard_denylist,
            path_is_strictly_within,
        };
        use crate::files::anchored::identity_of;
        use std::time::Duration;

        let current_id = identity_of(&self.staging_fd)
            .map_err(|e| CloneError::new(redact_url_credentials(&e.to_string())))?;
        if current_id != self.staging_id {
            return Err(CloneError::new(
                "Refusing to remove a replaced clone staging directory.",
            ));
        }

        let current_staging_path = match real_path_of_fd(&self.staging_fd) {
            Ok(path) => path,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => {
                return Err(CloneError::new(redact_url_credentials(&format!(
                    "Could not verify pinned staging path: {e}"
                ))));
            }
        };
        let redacted_staging = redact_url_credentials(&current_staging_path.display().to_string());
        let leftover_error = |why: &str| {
            let notice = redact_url_credentials(&format!(
                "Partial clone left on disk at {redacted_staging} ({why})."
            ));
            CloneError::new(notice.clone())
                .with_reason(Reason::DestinationNotEmpty)
                .with_leftover_notice(notice)
        };

        // 1. Confirm staging fd is still strictly inside the pinned allowed root, outside the hard
        //    denylist, AND still lives at its exact private `staging_name` inside `parent_fd`
        //    BEFORE deleting a single byte inside `staging_fd`.
        match verify_fd_strictly_within_root(&self.staging_fd, self.staging_id, self.root_id) {
            Ok(true) => {}
            Ok(false) => {
                return Err(
                    leftover_error("staging directory moved outside the allowed root")
                        .with_reason(Reason::DestinationOutsideAllowedRoots),
                );
            }
            Err(e) => return Err(leftover_error(&e.to_string())),
        }
        let current_root_path = real_path_of_fd(&self.root_fd)
            .map_err(|e| leftover_error(&format!("could not verify pinned root path: {e}")))?;
        let current_parent_path = real_path_of_fd(&self.parent_fd)
            .map_err(|e| leftover_error(&format!("could not verify pinned parent path: {e}")))?;
        if !path_is_strictly_within(
            &current_staging_path,
            &current_root_path,
            policy.insensitive,
        ) {
            return Err(
                leftover_error("staging directory is outside the allowed root")
                    .with_reason(Reason::DestinationOutsideAllowedRoots),
            );
        }
        if let Err(err) = check_hard_denylist(&current_staging_path, policy) {
            return Err(leftover_error(&err.detail).with_reason(err.reason));
        }
        if let Err(err) = check_canonical_destination_against_policy(
            &current_parent_path.join(&self.leaf_name),
            policy,
        ) {
            return Err(leftover_error(&err.detail).with_reason(err.reason));
        }
        if current_staging_path != current_parent_path.join(&self.staging_name) {
            return Err(leftover_error(
                "refusing to remove a moved clone staging directory",
            ));
        }
        match stat_at_nofollow(&self.parent_fd, &self.staging_name) {
            Ok((found_id, true)) if found_id == self.staging_id => {}
            Ok(_) => {
                return Err(leftover_error(
                    "refusing to remove a replaced clone staging directory",
                ));
            }
            Err(e) => {
                return Err(leftover_error(&format!(
                    "staging directory is no longer at its expected name ({e})"
                )));
            }
        }

        // 2. Delete contents strictly inside `self.staging_fd`, then unlink `staging_name` with
        //    plain `unlinkat(parent_fd, staging_name, AT_REMOVEDIR)` (NEVER `fchmod`ing the user's
        //    `parent_fd`).
        for attempt in 0..5 {
            match stat_at_nofollow(&self.parent_fd, &self.staging_name) {
                Ok((found_id, true)) if found_id == self.staging_id => {}
                Ok(_) => {
                    return Err(leftover_error(
                        "refusing to remove a replaced clone staging directory",
                    ));
                }
                Err(e) => {
                    return Err(leftover_error(&format!(
                        "staging directory moved before cleanup finished ({e})"
                    )));
                }
            }
            match remove_dir_contents_at(
                &self.staging_fd,
                0,
                (&self.parent_fd, &self.staging_name, self.staging_id),
            ) {
                Ok(()) => {
                    match stat_at_nofollow(&self.parent_fd, &self.staging_name) {
                        Ok((found_id, true)) if found_id == self.staging_id => {
                            match unlink_at(&self.parent_fd, &self.staging_name, libc::AT_REMOVEDIR)
                            {
                                Ok(()) => {}
                                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                                    // Confirm `staging_fd` was actually unlinked, not moved away.
                                    if real_path_of_fd(&self.staging_fd).is_ok() {
                                        return Err(leftover_error(
                                            "staging directory was moved before removal completed",
                                        ));
                                    }
                                }
                                Err(e) if attempt < 4 => {
                                    let _ = e;
                                    std::thread::sleep(Duration::from_millis(100));
                                    continue;
                                }
                                Err(e) => return Err(leftover_error(&e.to_string())),
                            }
                        }
                        Ok(_) => {
                            return Err(leftover_error(
                                "refusing to remove a replaced clone staging directory",
                            ));
                        }
                        Err(e) => {
                            if real_path_of_fd(&self.staging_fd).is_ok() {
                                return Err(leftover_error(&format!(
                                    "staging directory was moved before removal completed ({e})"
                                )));
                            }
                        }
                    }
                    #[cfg(test)]
                    super::clone_race_tests::pause_at(&self.dest_display_path, "cleanup");
                    return Ok(());
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(e) if attempt == 4 => return Err(leftover_error(&e.to_string())),
                Err(_) => std::thread::sleep(Duration::from_millis(100)),
            }
        }
        unreachable!()
    }
}

#[cfg(unix)]
fn classify_publish_conflict_unix(
    parent_fd: &OwnedFd,
    leaf_name: &OsStr,
    redacted_dest: &str,
    err: std::io::Error,
) -> CloneError {
    if let Ok(st) = lstat_at(parent_fd, leaf_name) {
        if st.is_symlink {
            return CloneError::unknown(format!(
                "Refusing to publish clone into symlink at {redacted_dest}; existing entry was left untouched."
            ))
            .with_reason(Reason::DestinationOutsideAllowedRoots);
        }
        if !st.is_dir {
            return CloneError::unknown(format!(
                "Destination {redacted_dest} is not a directory; existing file was left untouched."
            ))
            .with_reason(Reason::DestinationNotDirectory);
        }
    }
    match err.raw_os_error() {
        Some(libc::EEXIST | libc::ENOTEMPTY) => CloneError::unknown(format!(
            "Destination {redacted_dest} is not empty or was created concurrently while cloning; existing files were left untouched."
        ))
        .with_reason(Reason::DestinationNotEmpty),
        Some(libc::ENOTDIR) => CloneError::unknown(format!(
            "Destination {redacted_dest} is not a directory; existing file was left untouched."
        ))
        .with_reason(Reason::DestinationNotDirectory),
        _ => CloneError::unknown(redact_url_credentials(&format!(
            "Could not publish clone to {redacted_dest} ({err}); existing contents were left untouched."
        ))),
    }
}
