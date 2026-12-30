//! Authorized-root containment, sensitive-path filtering, and `O_NOFOLLOW` verification for
//! browser `tab_upload` paths.
//!
//! Fails closed whenever `allowed_roots` is empty, a root is overly broad or symlinked, a path is
//! relative or contains `..`, any component below the canonical root is a symlink, the path looks
//! like a credential or secret store, or the leaf is neither a readable regular file nor a directory whose
//! every entry passes the same checks (upload_guard_dir.rs).

#[path = "upload_guard_dir.rs"]
mod directory;
mod policy;
mod roots;
mod staging;

pub(crate) use directory::StagedUploadDir;
pub use policy::is_sensitive_upload_path;
pub(crate) use policy::strip_verbatim;
pub use roots::{
    AGENT_DOWNLOADS_DIR_NAME, ThreadUploadRootInput, UploadRootCandidate, UploadRootKind,
    UploadRootPolicy, agent_downloads_bucket, agent_downloads_dir_for_thread, agent_downloads_root,
    provision_thread_agent_downloads_dir, resolve_for_thread, resolve_host_home,
    resolve_safe_upload_roots, resolve_thread_upload_roots,
};
pub(crate) use staging::{StagedUpload, is_outside_upload_folders, stage_upload_file_path};
use staging::{open_under_canonical_root, sanitize_basename};

#[cfg(test)]
use {
    policy::canonicalize_clean,
    staging::validate_upload_file_path,
    std::ffi::OsStr,
    std::fs,
    std::path::{Path, PathBuf},
};

#[cfg(test)]
#[path = "upload_guard_tests.rs"]
mod tests;
