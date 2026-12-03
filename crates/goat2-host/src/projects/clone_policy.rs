//! Clone destination path policy, hard denylist, and TOCTOU-safe pinned-root creation.
//!
//! Security model:
//! 1. **Hard denylist (non-overridable)**: credential stores (`~/.ssh`, `~/.gnupg`, `~/.aws`,
//!    `~/.config/gh`, `~/.config/gcloud`, `~/.config/git`, `~/.kube`, `~/.docker`, `~/.azure`,
//!    `~/.password-store`, `~/.local/share/keyrings`, `~/.netrc`, `~/.git-credentials`,
//!    `~/.npmrc`, `~/.pypirc`), `~/Library/Keychains`, GOAT host data directories (`~/.goat`,
//!    `~/.goat2`, `~/.goat2-dev`, and the running host's `data_dir` outside its managed
//!    `<data_dir>/projects` subfolder), and GOAT-managed worktrees roots are ALWAYS refused with
//!    a readable reason regardless of explicit `allowed_roots` or `projects_root`.
//! 2. **Pinned-root TOCTOU protection (Unix)**: reuses `crate::files::anchored` (`openat` with
//!    `O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC`, `mkdirat`, and `fstat` `(dev, ino)`):
//!    - Pins the matching canonical allowed root first as an open directory descriptor (`OwnedFd`).
//!    - Creates and opens every relative path component beneath that root with `O_NOFOLLOW` and
//!      `O_DIRECTORY` (never following any symlink swapped into an intermediate parent or final
//!      component).
//!    - Verifies containment after opening by handle (`openat("..")` + `fstat` `(dev, ino)` walk
//!      reaching the pinned root handle) AND resolves the kernel realpath of the open handle
//!      (`/proc/self/fd/<fd>` on Linux, `fcntl(F_GETPATH)` on macOS), running the hard denylist
//!      and policy checks on that exact pinned realpath.
//!    - Hands that same pinned descriptor directly to `PinnedFolder` so `git clone` runs inside
//!      the verified directory handle via `fchdir`.

use std::path::{Component, Path, PathBuf};

use goat2_contracts::ProjectCloneFailureReason;

use super::clone::{CloneEffect, CloneError, FolderId, PinnedFolder, check_destination};
use super::named::NAMED_PROJECTS_DIR_NAME;

pub(crate) const CASE_INSENSITIVE_PATHS: bool = cfg!(any(target_os = "macos", windows));

/// Protected credential/secret stores relative to `$HOME` that NO explicit allowed root or
/// projects root may override.
pub(crate) const DENIED_HOME_CREDENTIAL_STORES: &[(&str, &str)] = &[
    (".ssh", "SSH keys directory (~/.ssh)"),
    (".gnupg", "GnuPG keyring directory (~/.gnupg)"),
    (".aws", "AWS credentials directory (~/.aws)"),
    (
        ".config/gh",
        "GitHub CLI credentials directory (~/.config/gh)",
    ),
    (
        ".config/gcloud",
        "Google Cloud credentials directory (~/.config/gcloud)",
    ),
    (".config/git", "Git configuration directory (~/.config/git)"),
    (".kube", "Kubernetes configuration directory (~/.kube)"),
    (".docker", "Docker credentials directory (~/.docker)"),
    (".azure", "Azure credentials directory (~/.azure)"),
    (
        ".password-store",
        "password store directory (~/.password-store)",
    ),
    (
        ".local/share/keyrings",
        "system keyrings directory (~/.local/share/keyrings)",
    ),
    (".netrc", "netrc credentials path (~/.netrc)"),
    (
        ".git-credentials",
        "Git credentials path (~/.git-credentials)",
    ),
    (".npmrc", "npm credentials path (~/.npmrc)"),
    (".pypirc", "PyPI credentials path (~/.pypirc)"),
    (
        "Library/Keychains",
        "macOS Keychains directory (~/Library/Keychains)",
    ),
];

/// Well-known GOAT host data directories relative to `$HOME`.
pub(crate) const DENIED_HOME_GOAT_DATA_DIRS: &[(&str, &str)] = &[
    (".goat", "GOAT host data directory (~/.goat)"),
    (".goat2", "GOAT host data directory (~/.goat2)"),
    (".goat2-dev", "GOAT host data directory (~/.goat2-dev)"),
];

/// Full destination containment and hard-denylist policy for guarded clones.
#[derive(Debug, Clone)]
pub struct ClonePathPolicy {
    pub home: Option<PathBuf>,
    pub allowed_roots: Vec<PathBuf>,
    pub data_dir: PathBuf,
    pub named_projects_root: PathBuf,
    pub managed_worktrees_roots: Vec<PathBuf>,
    pub insensitive: bool,
}

impl ClonePathPolicy {
    pub fn new(
        home: Option<PathBuf>,
        allowed_roots: Vec<PathBuf>,
        data_dir: PathBuf,
        named_projects_root: PathBuf,
        managed_worktrees_roots: Vec<PathBuf>,
    ) -> Self {
        Self {
            home,
            allowed_roots,
            data_dir,
            named_projects_root,
            managed_worktrees_roots,
            insensitive: CASE_INSENSITIVE_PATHS,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_case_policy(mut self, insensitive: bool) -> Self {
        self.insensitive = insensitive;
        self
    }

    /// Effective managed worktrees roots: always includes `<data_dir>/worktrees` plus any
    /// configured/previous managed worktrees roots.
    fn effective_worktrees_roots(&self) -> Vec<PathBuf> {
        let mut roots = vec![self.data_dir.join("worktrees")];
        for root in &self.managed_worktrees_roots {
            if !roots.iter().any(|r| r == root) {
                roots.push(root.clone());
            }
        }
        if let Some(home) = &self.home {
            for (rel, _) in DENIED_HOME_GOAT_DATA_DIRS {
                let candidate = home.join(rel).join("worktrees");
                if !roots.iter().any(|r| r == &candidate) {
                    roots.push(candidate);
                }
            }
        }
        roots
    }
}

/// Canonicalize the closest existing ancestor without accepting missing symlinks or traversal.
pub fn canonicalize_with_nonexistent_tail(path: &Path) -> Result<PathBuf, String> {
    if !path.is_absolute()
        || path
            .to_string_lossy()
            .split('/')
            .any(|part| part == "." || part == "..")
        || path
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return Err("Path must be absolute and contain no traversal.".into());
    }
    let mut ancestor = path;
    let mut tail = Vec::new();
    loop {
        match std::fs::symlink_metadata(ancestor) {
            Ok(_) => {
                let mut result = std::fs::canonicalize(ancestor).map_err(|e| e.to_string())?;
                for part in tail.iter().rev() {
                    result.push(part);
                }
                return Ok(result);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                tail.push(
                    ancestor
                        .file_name()
                        .ok_or_else(|| "No existing ancestor.".to_owned())?
                        .to_os_string(),
                );
                ancestor = ancestor
                    .parent()
                    .ok_or_else(|| "No existing ancestor.".to_owned())?;
            }
            Err(e) => return Err(e.to_string()),
        }
    }
}

pub fn default_clone_allowed_roots(
    named_projects_root: &Path,
    home: Option<&Path>,
) -> Vec<PathBuf> {
    let mut roots = vec![named_projects_root.to_path_buf()];
    if let Some(home) = home
        && !roots.iter().any(|r| r == home)
    {
        roots.push(home.to_path_buf());
    }
    roots
}

fn component_equal(a: &std::ffi::OsStr, b: &std::ffi::OsStr, insensitive: bool) -> bool {
    if insensitive {
        a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
    } else {
        a == b
    }
}

pub(crate) fn path_components_equal(a: &Path, b: &Path, insensitive: bool) -> bool {
    let a: Vec<_> = a.components().collect();
    let b: Vec<_> = b.components().collect();
    a.len() == b.len()
        && a.iter()
            .zip(b.iter())
            .all(|(a, b)| component_equal(a.as_os_str(), b.as_os_str(), insensitive))
}

pub(crate) fn path_is_same_or_within(dest: &Path, root: &Path, insensitive: bool) -> bool {
    let mut d = dest.components();
    root.components().all(|r| {
        d.next()
            .is_some_and(|c| component_equal(c.as_os_str(), r.as_os_str(), insensitive))
    })
}

pub(crate) fn path_is_strictly_within(dest: &Path, root: &Path, insensitive: bool) -> bool {
    path_is_same_or_within(dest, root, insensitive)
        && !path_components_equal(dest, root, insensitive)
}

fn strip_prefix_policy(
    dest: &Path,
    root: &Path,
    insensitive: bool,
) -> Option<Vec<std::ffi::OsString>> {
    if !path_is_strictly_within(dest, root, insensitive) {
        return None;
    }
    let root_len = root.components().count();
    let mut rel = Vec::new();
    for comp in dest.components().skip(root_len) {
        match comp {
            Component::Normal(seg) => rel.push(seg.to_os_string()),
            _ => return None,
        }
    }
    (!rel.is_empty()).then_some(rel)
}

fn resolve_case_conflicting_existing_path(
    path: &Path,
    insensitive: bool,
) -> std::io::Result<PathBuf> {
    if !insensitive {
        return Ok(path.to_path_buf());
    }
    let mut result = PathBuf::new();
    for component in path.components() {
        if let Component::Normal(name) = component {
            let exact = result.join(name);
            if std::fs::symlink_metadata(&exact).is_ok() {
                result = exact;
                continue;
            }
            match std::fs::read_dir(&result) {
                Ok(entries) => {
                    let mut found = None;
                    for entry in entries {
                        let entry = entry?;
                        if component_equal(&entry.file_name(), name, true) {
                            found = Some(entry.path());
                            break;
                        }
                    }
                    result = found.unwrap_or(exact);
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                    ) =>
                {
                    result = exact
                }
                Err(e) => return Err(e),
            }
        } else {
            result.push(component.as_os_str());
        }
    }
    Ok(result)
}

pub(crate) fn canonicalize_for_policy(path: &Path, insensitive: bool) -> Result<PathBuf, String> {
    let resolved =
        resolve_case_conflicting_existing_path(path, insensitive).map_err(|e| e.to_string())?;
    canonicalize_with_nonexistent_tail(&resolved)
}

fn denied(message: impl Into<String>) -> CloneError {
    CloneError::new(message).with_reason(ProjectCloneFailureReason::DestinationOutsideAllowedRoots)
}

/// Hard denylist checked on a resolved/pinned canonical path. No explicit `allowed_roots` or
/// `projects_root` can override these refusals.
pub fn check_hard_denylist(
    resolved_dest: &Path,
    policy: &ClonePathPolicy,
) -> Result<(), CloneError> {
    let insensitive = policy.insensitive;

    // 1. GOAT-managed worktrees roots (prevents cloning into another thread's worktree).
    for wt_root in policy.effective_worktrees_roots() {
        let canon_wt = canonicalize_for_policy(&wt_root, insensitive).unwrap_or(wt_root);
        if path_is_same_or_within(resolved_dest, &canon_wt, insensitive) {
            return Err(denied(
                "Destination is refused because it falls inside a GOAT-managed worktrees directory.",
            ));
        }
    }

    // 2. Credential and secret stores under `$HOME` (including `~/Library/Keychains`).
    let canon_home = policy
        .home
        .as_deref()
        .and_then(|h| canonicalize_for_policy(h, insensitive).ok());
    if let Some(home) = canon_home.as_deref() {
        for (rel, label) in DENIED_HOME_CREDENTIAL_STORES {
            let candidate = home.join(rel);
            let denied_path = canonicalize_for_policy(&candidate, insensitive).unwrap_or(candidate);
            if path_is_same_or_within(resolved_dest, &denied_path, insensitive) {
                return Err(denied(format!(
                    "Destination is refused because it falls inside a protected credential store ({label})."
                )));
            }
        }
    }

    // 3. Running host's `data_dir` and well-known GOAT host data directories (`~/.goat`,
    //    `~/.goat2`, `~/.goat2-dev`). Only the running host's own dedicated managed projects
    //    folder (`<data_dir>/projects`) is exempt from the running host's `data_dir` check; no
    //    explicit `allowed_roots` or misconfigured `projects_root` can open any other GOAT data
    //    directory or data_dir internals.
    let canon_data = canonicalize_for_policy(&policy.data_dir, insensitive)
        .map_err(|_| denied("Host data directory could not be resolved."))?;
    let canon_named = canonicalize_for_policy(&policy.named_projects_root, insensitive)
        .map_err(|_| denied("Managed projects directory could not be resolved."))?;
    let expected_host_projects = canon_data.join(NAMED_PROJECTS_DIR_NAME);
    let is_host_managed_projects_child =
        path_components_equal(&canon_named, &expected_host_projects, insensitive)
            && path_is_strictly_within(resolved_dest, &canon_named, insensitive);

    if path_is_same_or_within(resolved_dest, &canon_data, insensitive)
        && !is_host_managed_projects_child
    {
        return Err(denied(
            "Destination is refused because it falls inside the GOAT host data directory.",
        ));
    }

    if let Some(home) = canon_home.as_deref() {
        for (rel, label) in DENIED_HOME_GOAT_DATA_DIRS {
            let candidate = home.join(rel);
            let denied_path = canonicalize_for_policy(&candidate, insensitive).unwrap_or(candidate);
            if path_is_same_or_within(resolved_dest, &denied_path, insensitive) {
                // If the running host's own `data_dir` IS this directory or a subfolder of it
                // (e.g. `~/.goat2` or `~/.goat/desktop-nightly`), its dedicated
                // `<data_dir>/projects/<repo>` child stays usable; every other path inside this
                // GOAT data directory (and every other GOAT data directory) is strictly refused.
                let hosts_running_data_dir =
                    path_is_same_or_within(&canon_data, &denied_path, insensitive);
                if !(hosts_running_data_dir && is_host_managed_projects_child) {
                    return Err(denied(format!(
                        "Destination is refused because it falls inside a protected {label}."
                    )));
                }
            }
        }
    }

    Ok(())
}

/// Evaluate containment (`allowed_roots`, hard denylist, and hidden-`$HOME` policy) on an already
/// canonicalized path, returning the deepest matching canonical allowed root.
pub(super) fn check_canonical_destination_against_policy(
    dest: &Path,
    policy: &ClonePathPolicy,
) -> Result<PathBuf, CloneError> {
    let insensitive = policy.insensitive;
    let allowed = policy
        .allowed_roots
        .iter()
        .map(|root| root.display().to_string())
        .collect::<Vec<_>>()
        .join(", ");
    let invalid = || {
        denied(format!(
            "Destination is not permitted. Allowed roots: {allowed}. Within hidden home and Library folders, use an explicit allowed root or the projects folder; host data outside the projects folder is excluded."
        ))
    };

    // Always run the hard denylist first so sensitive/credential/GOAT-data/worktree destinations
    // produce their clear refusal reason regardless of allowed_roots or projects_root.
    check_hard_denylist(dest, policy)?;

    let mut canonical_roots = Vec::with_capacity(policy.allowed_roots.len());
    let mut matched_root: Option<PathBuf> = None;
    for root in &policy.allowed_roots {
        let root = canonicalize_for_policy(root, insensitive).map_err(|_| invalid())?;
        if path_is_strictly_within(dest, &root, insensitive)
            && matched_root
                .as_ref()
                .is_none_or(|best| root.components().count() > best.components().count())
        {
            matched_root = Some(root.clone());
        }
        canonical_roots.push(root);
    }
    let Some(matched_root) = matched_root else {
        return Err(invalid());
    };

    let named =
        canonicalize_for_policy(&policy.named_projects_root, insensitive).map_err(|_| invalid())?;
    if let Some(home) = policy.home.as_deref() {
        let home = canonicalize_for_policy(home, insensitive).map_err(|_| invalid())?;
        if path_is_strictly_within(dest, &home, insensitive) {
            let first = dest
                .components()
                .nth(home.components().count())
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .unwrap_or_default();
            let hidden = first.starts_with('.') || first.eq_ignore_ascii_case("library");
            let explicit = canonical_roots.iter().any(|root| {
                path_is_strictly_within(root, &home, insensitive)
                    && path_is_strictly_within(dest, root, insensitive)
            });
            if hidden && !path_is_strictly_within(dest, &named, insensitive) && !explicit {
                return Err(invalid());
            }
        }
    }

    Ok(matched_root)
}

pub fn validate_ws_clone_destination(
    raw: &str,
    home: Option<&Path>,
    allowed_roots: &[PathBuf],
    data_dir: &Path,
    named_projects_root: &Path,
) -> Result<PathBuf, CloneError> {
    let policy = ClonePathPolicy::new(
        home.map(Path::to_path_buf),
        allowed_roots.to_vec(),
        data_dir.to_path_buf(),
        named_projects_root.to_path_buf(),
        Vec::new(),
    );
    validate_ws_clone_destination_with_policy_struct(raw, &policy)
}

#[cfg(test)]
pub(crate) fn validate_ws_clone_destination_with_policy(
    raw: &str,
    home: Option<&Path>,
    allowed_roots: &[PathBuf],
    data_dir: &Path,
    named_projects_root: &Path,
    insensitive: bool,
) -> Result<PathBuf, CloneError> {
    let policy = ClonePathPolicy::new(
        home.map(Path::to_path_buf),
        allowed_roots.to_vec(),
        data_dir.to_path_buf(),
        named_projects_root.to_path_buf(),
        Vec::new(),
    )
    .with_case_policy(insensitive);
    validate_ws_clone_destination_with_policy_struct(raw, &policy)
}

pub fn validate_ws_clone_destination_with_policy_struct(
    raw: &str,
    policy: &ClonePathPolicy,
) -> Result<PathBuf, CloneError> {
    let dest = validate_clone_path_with_policy_struct(raw, policy)?;
    check_destination(&dest)?;
    Ok(dest)
}

pub(crate) fn validate_clone_path_with_policy_struct(
    raw: &str,
    policy: &ClonePathPolicy,
) -> Result<PathBuf, CloneError> {
    let invalid =
        || denied("Destination path is invalid or contains a symlink/traversal component.");
    if raw.trim().is_empty() || raw.chars().any(char::is_control) || raw.starts_with('-') {
        return Err(invalid());
    }
    let path = if raw == "~" {
        policy.home.as_deref().ok_or_else(invalid)?.to_path_buf()
    } else if let Some(rest) = raw.strip_prefix("~/") {
        policy.home.as_deref().ok_or_else(invalid)?.join(rest)
    } else {
        PathBuf::from(raw)
    };
    if !path.is_absolute()
        || path
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
        || std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink())
    {
        return Err(invalid());
    }
    let dest = canonicalize_for_policy(&path, policy.insensitive).map_err(|_| invalid())?;
    check_canonical_destination_against_policy(&dest, policy)?;
    Ok(dest)
}

/// Result of preparing a pinned private staging directory for a clone beneath its allowed root.
pub(crate) struct PinnedDestination {
    pub folder: PinnedFolder,
    pub id: Option<FolderId>,
    pub real_path: PathBuf,
    pub created: bool,
    pub staged: super::clone_cleanup::StagedCloneHandle,
}

/// Resolve and pin the allowed root first, walk/create every parent component beneath it without
/// following symlinks (`openat(O_NOFOLLOW | O_DIRECTORY)` + `mkdirat`), verify the destination
/// leaf is either absent or an empty real directory, and create a private sibling staging
/// directory (`.goat-clone-staging-<uuid>`, mode `0o700`) inside the pinned parent.
///
/// `git clone` runs strictly inside the private staging directory and is atomically published into
/// the destination only after `git` succeeds.
pub(crate) fn open_pinned_destination(
    destination: &Path,
    policy: &ClonePathPolicy,
) -> Result<PinnedDestination, CloneError> {
    let matched_root = check_canonical_destination_against_policy(destination, policy)?;
    #[cfg(unix)]
    {
        open_pinned_destination_unix(destination, &matched_root, policy)
    }
    #[cfg(not(unix))]
    {
        super::clone_fallback::open_pinned_destination_fallback(destination, &matched_root, policy)
    }
}

#[cfg(unix)]
fn open_pinned_destination_unix(
    destination: &Path,
    matched_root: &Path,
    policy: &ClonePathPolicy,
) -> Result<PinnedDestination, CloneError> {
    use super::clone_cleanup::{CLONE_STAGING_PREFIX, StagedCloneHandle, UnixStagedCloneInit};
    use super::clone_unix_fd::{
        check_dir_fd_empty, mkdir_at_mode, mode_of_fd, real_path_of_fd,
        rollback_empty_created_leaf_unix, stat_at_nofollow, verify_fd_strictly_within_root,
        verify_private_staging_fd,
    };
    use crate::files::anchored::{identity_of, mkdir_at, open_dir_at};
    use std::ffi::OsString;
    use std::os::fd::OwnedFd;

    let relative = strip_prefix_policy(destination, matched_root, policy.insensitive)
        .ok_or_else(|| denied("Destination is outside the allowed root."))?;
    let total = relative.len();
    if total == 0 {
        return Err(denied("Destination is outside the allowed root."));
    }

    // 1. Pin the matching allowed root FIRST (walking from `/` with O_NOFOLLOW | O_DIRECTORY).
    let root_fd = open_or_create_pinned_root(matched_root)?;
    let root_id = identity_of(&root_fd).map_err(|e| CloneError::new(e.to_string()))?;

    // 2. Walk and create every parent component beneath `root_fd` with NO symlink following,
    //    stopping at `parent_fd` without creating `leaf_name`.
    let mut parent_fd: OwnedFd = root_fd
        .try_clone()
        .map_err(|e| CloneError::new(e.to_string()))?;
    for seg in &relative[..total - 1] {
        let child_fd = match open_dir_at(&parent_fd, seg) {
            Ok(fd) => fd,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                match mkdir_at(&parent_fd, seg) {
                    Ok(()) => {}
                    Err(mkdir_err) if mkdir_err.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(mkdir_err) => {
                        return Err(CloneError::new(mkdir_err.to_string()));
                    }
                }
                open_dir_at(&parent_fd, seg).map_err(|open_err| {
                    classify_open_dir_error(&parent_fd, seg, open_err, CloneEffect::None)
                })?
            }
            Err(err) => {
                return Err(classify_open_dir_error(
                    &parent_fd,
                    seg,
                    err,
                    CloneEffect::None,
                ));
            }
        };
        parent_fd = child_fd;
    }

    let leaf_name = relative[total - 1].clone();
    let parent_id = identity_of(&parent_fd).map_err(|e| CloneError::new(e.to_string()))?;

    // 3. Verify `parent_fd` is equal to or strictly inside `root_fd` by handle and kernel path,
    //    and re-run the hard denylist + policy on `pinned_parent_path / leaf_name`.
    if parent_id != root_id {
        match verify_fd_strictly_within_root(&parent_fd, parent_id, root_id) {
            Ok(true) => {}
            Ok(false) => {
                return Err(denied("Pinned clone parent escaped the allowed root.")
                    .with_effect(CloneEffect::None));
            }
            Err(e) => return Err(CloneError::new(e.to_string()).with_effect(CloneEffect::None)),
        }
    }
    let pinned_root_path = real_path_of_fd(&root_fd).map_err(|e| {
        CloneError::new(format!("Could not verify pinned root path: {e}"))
            .with_effect(CloneEffect::None)
    })?;
    let pinned_parent_path = real_path_of_fd(&parent_fd).map_err(|e| {
        CloneError::new(format!("Could not verify pinned parent path: {e}"))
            .with_effect(CloneEffect::None)
    })?;
    if pinned_parent_path != pinned_root_path
        && !path_is_strictly_within(&pinned_parent_path, &pinned_root_path, policy.insensitive)
    {
        return Err(
            denied("Pinned clone destination is outside the allowed root.")
                .with_effect(CloneEffect::None),
        );
    }
    let pinned_dest_path = pinned_parent_path.join(&leaf_name);
    check_canonical_destination_against_policy(&pinned_dest_path, policy)
        .map_err(|e| e.with_effect(CloneEffect::None))?;

    // 4. Inspect `leaf_name` inside `parent_fd` without creating it: must be absent or an empty
    //    real directory (symlinks, files, and non-empty directories are refused with `None` effect).
    let (existed_empty, existing_dest_id, publish_mode) = match open_dir_at(&parent_fd, &leaf_name)
    {
        Ok(existing_fd) => {
            check_dir_fd_empty(&existing_fd, CloneEffect::None)?;
            let existing_id = identity_of(&existing_fd)
                .map_err(|e| CloneError::new(e.to_string()).with_effect(CloneEffect::None))?;
            match verify_fd_strictly_within_root(&existing_fd, existing_id, root_id) {
                Ok(true) => {}
                Ok(false) => {
                    return Err(denied("Pinned clone destination escaped the allowed root.")
                        .with_effect(CloneEffect::None));
                }
                Err(e) => {
                    return Err(CloneError::new(e.to_string()).with_effect(CloneEffect::None));
                }
            }
            let existing_real = real_path_of_fd(&existing_fd).map_err(|e| {
                CloneError::new(format!("Could not verify pinned destination path: {e}"))
                    .with_effect(CloneEffect::None)
            })?;
            if !path_is_strictly_within(&existing_real, &pinned_root_path, policy.insensitive) {
                return Err(
                    denied("Pinned clone destination is outside the allowed root.")
                        .with_effect(CloneEffect::None),
                );
            }
            check_canonical_destination_against_policy(&existing_real, policy)
                .map_err(|e| e.with_effect(CloneEffect::None))?;
            let mode = mode_of_fd(&existing_fd).unwrap_or(0o755 as libc::mode_t);
            (true, Some(existing_id), mode)
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            let parent_mode = mode_of_fd(&parent_fd).unwrap_or(0o755 as libc::mode_t);
            let mode = (parent_mode & (0o755 as libc::mode_t)) | (0o700 as libc::mode_t);
            (false, None, mode)
        }
        Err(err) => {
            return Err(classify_open_dir_error(
                &parent_fd,
                &leaf_name,
                err,
                CloneEffect::None,
            ));
        }
    };

    // 5. Create our private sibling staging directory (mode `0o700`, 128-bit UUID) inside
    //    `parent_fd`. `git clone` runs exclusively here so neither real `git`'s `KEEP_TOPLEVEL`
    //    exit handler nor host cleanup can ever touch `destination`.
    let staging_name = OsString::from(format!(
        "{CLONE_STAGING_PREFIX}{}",
        uuid::Uuid::new_v4().simple()
    ));
    mkdir_at_mode(&parent_fd, &staging_name, 0o700 as libc::mode_t)
        .map_err(|e| CloneError::new(e.to_string()).with_effect(CloneEffect::None))?;
    #[cfg(test)]
    super::clone_race_tests::pause_at(destination, "after_staging_mkdir");

    let staging_fd = match open_dir_at(&parent_fd, &staging_name) {
        Ok(fd) => fd,
        Err(open_err) => {
            return Err(classify_open_dir_error(
                &parent_fd,
                &staging_name,
                open_err,
                CloneEffect::None,
            ));
        }
    };
    // Verify the opened descriptor is a private `0o700` directory owned by this UID before
    // adopting it or rolling it back (defends against substitution between `mkdirat` and `openat`).
    match verify_private_staging_fd(&staging_fd) {
        Ok(true) => {}
        Ok(false) => {
            return Err(
                denied("Refusing to adopt a replaced clone staging directory.")
                    .with_effect(CloneEffect::None),
            );
        }
        Err(e) => return Err(CloneError::new(e.to_string()).with_effect(CloneEffect::None)),
    }
    let staging_id = match identity_of(&staging_fd) {
        Ok(id) => id,
        Err(e) => return Err(CloneError::new(e.to_string()).with_effect(CloneEffect::None)),
    };
    let rollback = || {
        rollback_empty_created_leaf_unix(&parent_fd, &staging_name, Some(staging_id));
    };

    if let Err(err) = check_dir_fd_empty(&staging_fd, CloneEffect::None) {
        rollback();
        return Err(err.with_effect(CloneEffect::None));
    }
    match stat_at_nofollow(&parent_fd, &staging_name) {
        Ok((found_id, true)) if found_id == staging_id => {}
        _ => {
            return Err(
                denied("Refusing to adopt a replaced clone staging directory.")
                    .with_effect(CloneEffect::None),
            );
        }
    }
    match verify_fd_strictly_within_root(&staging_fd, staging_id, root_id) {
        Ok(true) => {}
        Ok(false) => {
            rollback();
            return Err(
                denied("Pinned clone staging directory escaped the allowed root.")
                    .with_effect(CloneEffect::None),
            );
        }
        Err(e) => {
            rollback();
            return Err(CloneError::new(e.to_string()).with_effect(CloneEffect::None));
        }
    }
    let pinned_staging_path = match real_path_of_fd(&staging_fd) {
        Ok(p) => p,
        Err(e) => {
            rollback();
            return Err(
                CloneError::new(format!("Could not verify pinned staging path: {e}"))
                    .with_effect(CloneEffect::None),
            );
        }
    };
    let pinned_parent_after = match real_path_of_fd(&parent_fd) {
        Ok(p) => p,
        Err(e) => {
            rollback();
            return Err(
                CloneError::new(format!("Could not verify pinned parent path: {e}"))
                    .with_effect(CloneEffect::None),
            );
        }
    };
    if pinned_staging_path != pinned_parent_after.join(&staging_name)
        || !path_is_strictly_within(&pinned_staging_path, &pinned_root_path, policy.insensitive)
    {
        rollback();
        return Err(
            denied("Pinned clone staging directory is outside the allowed root.")
                .with_effect(CloneEffect::None),
        );
    }
    if let Err(err) = check_hard_denylist(&pinned_staging_path, policy) {
        rollback();
        return Err(err.with_effect(CloneEffect::None));
    }
    let final_dest_path = pinned_parent_after.join(&leaf_name);
    if let Err(err) = check_canonical_destination_against_policy(&final_dest_path, policy) {
        rollback();
        return Err(err.with_effect(CloneEffect::None));
    }

    let git_staging_fd = match staging_fd.try_clone() {
        Ok(fd) => fd,
        Err(e) => {
            rollback();
            return Err(CloneError::new(e.to_string()).with_effect(CloneEffect::None));
        }
    };

    Ok(PinnedDestination {
        folder: PinnedFolder::from_owned_fd(git_staging_fd),
        id: existing_dest_id,
        real_path: final_dest_path.clone(),
        created: !existed_empty,
        staged: StagedCloneHandle::new_unix(UnixStagedCloneInit {
            root_fd,
            root_id,
            parent_fd,
            parent_id,
            leaf_name,
            staging_name,
            staging_fd,
            staging_id,
            existed_empty,
            existing_dest_id,
            publish_mode,
            dest_display_path: final_dest_path,
        }),
    })
}

#[cfg(unix)]
fn path_has_symlink_component(path: &Path) -> bool {
    let mut cur = PathBuf::new();
    for component in path.components() {
        cur.push(component.as_os_str());
        if std::fs::symlink_metadata(&cur).is_ok_and(|m| m.file_type().is_symlink()) {
            return true;
        }
    }
    false
}

#[cfg(unix)]
fn open_or_create_pinned_root(matched_root: &Path) -> Result<std::os::fd::OwnedFd, CloneError> {
    use crate::files::anchored::{mkdir_at, open_dir_at, open_root};

    match open_root(matched_root) {
        Ok(fd) => return Ok(fd),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err)
            if err.raw_os_error() == Some(libc::ELOOP)
                || (err.raw_os_error() == Some(libc::ENOTDIR)
                    && path_has_symlink_component(matched_root)) =>
        {
            return Err(denied(
                "Allowed root contains a symlink component, which is not permitted.",
            ));
        }
        Err(err) => return Err(CloneError::new(err.to_string())),
    }

    // Find the deepest existing ancestor of `matched_root`, pin it with `open_root`, and create
    // only missing tail segments via `mkdir_at` + `open_dir_at` (no symlink following).
    let mut existing = matched_root;
    let mut missing = Vec::new();
    while std::fs::symlink_metadata(existing)
        .err()
        .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound)
    {
        let name = existing
            .file_name()
            .ok_or_else(|| denied("Allowed root has no existing ancestor."))?;
        missing.push(name.to_os_string());
        existing = existing
            .parent()
            .ok_or_else(|| denied("Allowed root has no existing ancestor."))?;
    }
    let mut fd = open_root(existing).map_err(|err| {
        if err.raw_os_error() == Some(libc::ELOOP)
            || (err.raw_os_error() == Some(libc::ENOTDIR) && path_has_symlink_component(existing))
        {
            denied("Allowed root contains a symlink component, which is not permitted.")
        } else {
            CloneError::new(err.to_string())
        }
    })?;
    for seg in missing.iter().rev() {
        match mkdir_at(&fd, seg) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(CloneError::new(e.to_string())),
        }
        fd = open_dir_at(&fd, seg)
            .map_err(|e| classify_open_dir_error(&fd, seg, e, CloneEffect::None))?;
    }
    Ok(fd)
}

#[cfg(unix)]
fn classify_open_dir_error(
    parent_fd: &std::os::fd::OwnedFd,
    segment: &std::ffi::OsStr,
    err: std::io::Error,
    effect: CloneEffect,
) -> CloneError {
    if err.raw_os_error() == Some(libc::ELOOP) || is_symlink_at(parent_fd, segment) {
        return denied("Destination path contains a symlink component, which is not permitted.")
            .with_effect(effect);
    }
    if err.raw_os_error() == Some(libc::ENOTDIR) {
        return CloneError::new("Destination path is not a directory.")
            .with_reason(ProjectCloneFailureReason::DestinationNotDirectory)
            .with_effect(effect);
    }
    CloneError::new(err.to_string()).with_effect(effect)
}

#[cfg(unix)]
fn is_symlink_at(parent_fd: &std::os::fd::OwnedFd, segment: &std::ffi::OsStr) -> bool {
    use std::ffi::CString;
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::OsStrExt;

    let Ok(name) = CString::new(segment.as_bytes()) else {
        return false;
    };
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: valid directory fd, NUL-terminated name, valid stat out-pointer.
    let rc = unsafe {
        libc::fstatat(
            parent_fd.as_raw_fd(),
            name.as_ptr(),
            &mut stat,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    rc == 0 && (stat.st_mode & libc::S_IFMT) == libc::S_IFLNK
}
