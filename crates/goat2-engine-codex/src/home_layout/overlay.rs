//! Platform overlay materialization for per-instance Codex homes (`HomeLayout::AuthOverlay`).
//!
//! - Unix: every shared entry is a symbolic link to the shared home (exact v1 parity).
//! - Windows: standard users cannot create symbolic links without Developer Mode or
//!   `SeCreateSymbolicLinkPrivilege`. Directories try `symlink_dir`, then an NTFS directory
//!   junction (`goat2_engine_api::windows_junction`, no privilege needed, local drives only); files
//!   try `symlink_file`, then NTFS `hard_link` (same volume, no privilege needed), then atomic
//!   owner-only copies tracked in `.goat-overlay-manifest.json` (works across volumes/filesystems).
//!   SQLite databases are neither linked nor copied there: SQLite keeps a database's log beside the
//!   name it was opened by, so one database open under two names loses writes. Codex is told to open
//!   them in the shared home instead ([super::HomeLayout::push_env]).
//!   Private account files (`auth.json`, `auth.lock`, `auth.json.lock`, `models_cache.json`) are
//!   never linked or copied (matched case-insensitively on Windows), and hard-linked or symlinked
//!   `auth.json` is refused fail-closed.

use std::io;
use std::path::{Path, PathBuf};

use goat2_engine_api::private_fs;

use super::overlay_manifest::{
    ManagedEntry, ManagedKind, OVERLAY_MANIFEST_NAME, OVERLAY_TEMP_PREFIX, OverlayManifest,
    atomic_private_copy, entry_filename, load_manifest, manifest_key, save_or_remove_manifest,
    sha256_file, try_atomic_hard_link,
};
#[cfg(unix)]
use super::overlay_ops::UnixOps;
#[cfg(windows)]
use super::overlay_ops::WindowsOps;
use super::overlay_ops::{
    FallbackMode, LinkState, OverlayOps, SimulatedFallbackOps, fs_error, is_directory_symlink_meta,
    is_in_use_error, is_link_refused_error, is_symlink_fallback_error,
};
use super::{HomeLayoutError, Materialized, absolute};

/// v1 `KNOWN_SHARED_DIRECTORIES`: created in the shared home and always linked.
const KNOWN_SHARED_DIRECTORIES: [&str; 11] = [
    "sessions",
    "archived_sessions",
    "sqlite",
    "shell_snapshots",
    "worktrees",
    "skills",
    "plugins",
    "cache",
    "logs",
    "mcp-oauth-locks",
    "thread-writer-locks",
];

/// v1 `PRIVATE_ENTRY_NAMES`: the account's own files (auth.lock guards the private auth.json),
/// plus auth.json.lock, which codex 0.167.0 keeps beside auth.json.
const PRIVATE_ENTRY_NAMES: [&str; 4] = [
    "auth.json",
    "auth.lock",
    "auth.json.lock",
    "models_cache.json",
];

/// v1 `SHADOW_LOCAL_ENTRY_NAMES` (Finder keeps .DS_Store per folder).
const SHADOW_LOCAL_ENTRY_NAMES: [&str; 4] = ["log", "memories", "tmp", ".DS_Store"];

/// v1 `REPLACEABLE_SHARED_RUNTIME_ENTRIES`: Codex may create these locally first; they guard shared
/// state, so a local one is replaced by the shared link.
const REPLACEABLE_SHARED_RUNTIME_ENTRIES: [&str; 3] = [
    "mcp-oauth-locks",
    "thread-writer-locks",
    ".sqlite-maintenance.lock",
];

/// Folders Codex makes for itself, some at its first start (seen with 0.180.0 on Windows). There they
/// are created in the shared home and linked like [KNOWN_SHARED_DIRECTORIES]: an account whose Codex
/// started first would otherwise hold its own, and be refused once the shared home has them too.
const WINDOWS_STATE_DIRECTORIES: [&str; 4] =
    [".sandbox", ".sandbox-bin", ".sandbox-secrets", ".tmp"];

/// Files Codex makes for itself. On Windows an account that already holds its own keeps it.
const WINDOWS_STATE_FILES: [&str; 7] = [
    ".personality_migration",
    ".sandbox_migration",
    "cap_sid",
    "history.jsonl",
    "installation_id",
    "session_index.jsonl",
    "version.json",
];

pub(super) fn materialize_overlay(
    shared: &Path,
    effective: &Path,
) -> Result<Materialized, HomeLayoutError> {
    #[cfg(unix)]
    {
        materialize_overlay_with_ops(shared, effective, &UnixOps)
    }
    #[cfg(windows)]
    {
        materialize_overlay_with_ops(shared, effective, &WindowsOps)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (shared, effective);
        Err(HomeLayoutError::Unsupported)
    }
}

/// Runs overlay materialization under a simulated Windows fallback mode (for cross-platform tests
/// verifying no-symlink hardlink and cross-volume atomic copy-with-sync behavior on Linux/macOS).
#[doc(hidden)]
pub fn materialize_overlay_simulated(
    shared: &Path,
    effective: &Path,
    mode: FallbackMode,
) -> Result<Materialized, HomeLayoutError> {
    materialize_overlay_with_ops(shared, effective, &SimulatedFallbackOps { mode })
}

fn name_matches(a: &str, b: &str, case_insensitive: bool) -> bool {
    if case_insensitive {
        a.eq_ignore_ascii_case(b)
    } else {
        a == b
    }
}

fn prefix_matches(name: &str, prefix: &str, case_insensitive: bool) -> bool {
    if case_insensitive {
        name.len() >= prefix.len()
            && name.is_char_boundary(prefix.len())
            && name[..prefix.len()].eq_ignore_ascii_case(prefix)
    } else {
        name.starts_with(prefix)
    }
}

fn is_excluded_entry(name: &str, case_insensitive: bool) -> bool {
    PRIVATE_ENTRY_NAMES
        .iter()
        .any(|p| name_matches(name, p, case_insensitive))
        || SHADOW_LOCAL_ENTRY_NAMES
            .iter()
            .any(|s| name_matches(name, s, case_insensitive))
        || name_matches(name, OVERLAY_MANIFEST_NAME, case_insensitive)
        || prefix_matches(name, OVERLAY_TEMP_PREFIX, case_insensitive)
}

fn is_replaceable_runtime_entry(name: &str, case_insensitive: bool) -> bool {
    REPLACEABLE_SHARED_RUNTIME_ENTRIES
        .iter()
        .any(|r| name_matches(name, r, case_insensitive))
}

/// Whether `names` (Codex's own state) has `name`. Only the Windows path asks.
fn is_state_entry(names: &[&str], name: &str) -> bool {
    names.iter().any(|n| n.eq_ignore_ascii_case(name))
}

/// A SQLite database, or one of the files SQLite keeps beside it.
fn is_database_file(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    [".sqlite", ".sqlite-wal", ".sqlite-shm", ".sqlite-journal"]
        .iter()
        .any(|suffix| name.ends_with(suffix))
}

fn ensure_plain_effective_dir(effective: &Path) -> Result<(), HomeLayoutError> {
    match std::fs::symlink_metadata(effective) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(fs_error("makeDirectory", effective, None)(err)),
        Ok(meta) if private_fs::is_link_or_reparse_point(&meta) || !meta.is_dir() => {
            Err(HomeLayoutError::FileSystem {
                operation: "makeDirectory",
                path: effective.to_path_buf(),
                target: None,
                source: io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "instance home must be a plain directory",
                ),
            })
        }
        Ok(_) => Ok(()),
    }
}

/// Finds all entries in `dir` matching `target_name` (including exact path even if not listed,
/// plus case-insensitive matches in `dir` when `case_insensitive` is true).
fn matching_entry_paths(
    dir: &Path,
    target_name: &str,
    case_insensitive: bool,
) -> Result<Vec<PathBuf>, HomeLayoutError> {
    let mut out = Vec::new();
    if case_insensitive && let Ok(read) = std::fs::read_dir(dir) {
        for entry in read {
            let entry = entry.map_err(fs_error("readDirectory", dir, None))?;
            if let Ok(name) = entry.file_name().into_string()
                && name_matches(&name, target_name, true)
            {
                out.push(dir.join(name));
            }
        }
    }
    let exact = dir.join(target_name);
    if !out.iter().any(|p| p == &exact) {
        out.push(exact);
    }
    Ok(out)
}

fn verify_auth_isolated(
    shared: &Path,
    effective: &Path,
    ops: &dyn OverlayOps,
) -> Result<(), HomeLayoutError> {
    let ci = ops.case_insensitive();
    let effective_auths = matching_entry_paths(effective, "auth.json", ci)?;
    let shared_auths = matching_entry_paths(shared, "auth.json", ci)?;
    for auth in effective_auths {
        match ops.link_state(&auth)? {
            LinkState::Symlink { .. } | LinkState::Junction(_) | LinkState::OtherReparsePoint => {
                return Err(HomeLayoutError::PrivateEntrySymlink {
                    entry: "auth.json".into(),
                    path: auth,
                });
            }
            LinkState::PlainFile => {
                for shared_auth in &shared_auths {
                    if private_fs::same_file_identity(&auth, shared_auth).map_err(fs_error(
                        "readLink",
                        &auth,
                        Some(shared_auth),
                    ))? {
                        return Err(HomeLayoutError::PrivateEntryShared {
                            entry: "auth.json".into(),
                            path: auth,
                        });
                    }
                }
                // Tighten pre-existing private auth.json to owner-only permissions (defense in depth).
                private_fs::restrict_file(&auth).map_err(fs_error(
                    "setPermissions",
                    &auth,
                    None,
                ))?;
            }
            LinkState::Missing | LinkState::PlainDir | LinkState::Other => {}
        }
    }
    Ok(())
}

fn cleanup_secondary_private_entries(
    shared: &Path,
    effective: &Path,
    ops: &dyn OverlayOps,
) -> Result<(), HomeLayoutError> {
    let ci = ops.case_insensitive();
    for name in PRIVATE_ENTRY_NAMES.iter().filter(|n| **n != "auth.json") {
        let effective_paths = matching_entry_paths(effective, name, ci)?;
        let shared_paths = matching_entry_paths(shared, name, ci)?;
        for path in effective_paths {
            let state = ops.link_state(&path)?;
            match state {
                LinkState::Symlink { .. } | LinkState::Junction(_) => {
                    ops.remove_link(&path, &state)
                        .map_err(fs_error("remove", &path, None))?;
                }
                LinkState::OtherReparsePoint => {
                    std::fs::remove_dir(&path)
                        .or_else(|_| std::fs::remove_file(&path))
                        .map_err(fs_error("remove", &path, None))?;
                }
                LinkState::PlainFile => {
                    for shared_path in &shared_paths {
                        if private_fs::same_file_identity(&path, shared_path).map_err(fs_error(
                            "readLink",
                            &path,
                            Some(shared_path),
                        ))? {
                            std::fs::remove_file(&path).map_err(fs_error("remove", &path, None))?;
                            break;
                        }
                    }
                }
                _ => {}
            }
        }
    }
    Ok(())
}

pub(super) fn materialize_overlay_with_ops(
    shared: &Path,
    effective: &Path,
    ops: &dyn OverlayOps,
) -> Result<Materialized, HomeLayoutError> {
    let ci = ops.case_insensitive();
    if ops.paths_match(shared, effective) {
        return Err(HomeLayoutError::PathConflict {
            shared: shared.to_path_buf(),
            effective: effective.to_path_buf(),
        });
    }
    ensure_plain_effective_dir(effective)?;
    std::fs::create_dir_all(shared).map_err(fs_error("makeDirectory", shared, None))?;
    private_fs::create_private_dir_all(effective).map_err(fs_error(
        "makeDirectory",
        effective,
        None,
    ))?;
    ensure_plain_effective_dir(effective)?;
    if private_fs::same_file_identity(shared, effective).map_err(fs_error(
        "makeDirectory",
        effective,
        Some(shared),
    ))? {
        return Err(HomeLayoutError::PathConflict {
            shared: shared.to_path_buf(),
            effective: effective.to_path_buf(),
        });
    }
    let state_directories: &[&str] = if ops.allow_fallback() {
        &WINDOWS_STATE_DIRECTORIES
    } else {
        &[]
    };
    let known_directories = || KNOWN_SHARED_DIRECTORIES.iter().chain(state_directories);
    for dir in known_directories() {
        let path = shared.join(dir);
        std::fs::create_dir_all(&path).map_err(fs_error("makeDirectory", &path, None))?;
    }

    let mut entries: Vec<String> = known_directories().map(|s| (*s).to_string()).collect();
    for entry in std::fs::read_dir(shared).map_err(fs_error("readDirectory", shared, None))? {
        let entry = entry.map_err(fs_error("readDirectory", shared, None))?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if ops.allow_fallback() && is_database_file(&name) {
            continue;
        }
        if !is_excluded_entry(&name, ci) && !entries.iter().any(|e| name_matches(e, &name, ci)) {
            entries.push(name);
        }
    }

    cleanup_secondary_private_entries(shared, effective, ops)?;
    verify_auth_isolated(shared, effective, ops)?;

    let (mut manifest, manifest_existed) = if ops.allow_fallback() {
        load_manifest(effective, ci)?
    } else {
        (OverlayManifest::default(), false)
    };
    let original_manifest = manifest.clone();

    let mut out = Materialized::default();
    for name in &entries {
        let kept = if ops.allow_fallback() {
            ensure_fallback_entry(shared, effective, name, &mut manifest, ops)?
        } else {
            ensure_strict_symlink(shared, effective, name, ops)?
        };
        if kept {
            out.kept_local_thread_writer_locks = true;
        }
    }

    if ops.allow_fallback() {
        release_database_links(shared, effective, &mut manifest, ops)?;
        cleanup_stale_manifest_entries(effective, &entries, &mut manifest, ops)?;
        if manifest != original_manifest || (manifest_existed && manifest.entries.is_empty()) {
            save_or_remove_manifest(effective, &manifest)?;
        }
    }

    verify_auth_isolated(shared, effective, ops)?;
    Ok(out)
}

/// Removes the links to the shared databases that older setups made. A database the instance made
/// itself stays, and so does a copy: the log beside it may hold what only this account wrote. Windows
/// does not remove a name of a file that a running Codex holds open. When that is the first account's
/// Codex, the link waits for a later setup. When it is one this account's older setup started, with a
/// log of its own, nothing else may open the database until that Codex ends.
fn release_database_links(
    shared: &Path,
    effective: &Path,
    manifest: &mut OverlayManifest,
    ops: &dyn OverlayOps,
) -> Result<(), HomeLayoutError> {
    let ci = ops.case_insensitive();
    for entry in std::fs::read_dir(effective).map_err(fs_error("readDirectory", effective, None))? {
        let entry = entry.map_err(fs_error("readDirectory", effective, None))?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if !is_database_file(&name) {
            continue;
        }
        let (link, target) = (effective.join(&name), shared.join(&name));
        let key = manifest_key(&name, ci);
        let state = ops.link_state(&link)?;
        let removed = match &state {
            LinkState::Symlink {
                target: existing, ..
            } if ops.paths_match(&absolute(&effective.join(existing)), &target) => {
                ops.remove_link(&link, &state)
            }
            LinkState::PlainFile
                if private_fs::same_file_identity(&link, &target).map_err(fs_error(
                    "readLink",
                    &link,
                    Some(&target),
                ))? =>
            {
                std::fs::remove_file(&link)
            }
            _ => Ok(()),
        };
        match removed {
            Ok(()) => {}
            Err(err) if is_in_use_error(&err) => {
                let log = format!("{name}-wal");
                if is_own_file_in_use(&effective.join(&log), &shared.join(&log))? {
                    return Err(HomeLayoutError::DatabaseInUse {
                        entry: name,
                        path: link,
                    });
                }
                continue;
            }
            Err(err) => return Err(fs_error("remove", &link, None)(err)),
        }
        manifest.entries.remove(&key);
    }
    Ok(())
}

/// Whether another program has `own` open, a file that is not the one at `shared`.
fn is_own_file_in_use(own: &Path, shared: &Path) -> Result<bool, HomeLayoutError> {
    if private_fs::same_file_identity(own, shared).map_err(fs_error(
        "readLink",
        own,
        Some(shared),
    ))? {
        return Ok(false);
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, 0);
    match options.open(own) {
        Ok(_) => Ok(false),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(err) if is_in_use_error(&err) => Ok(true),
        Err(err) => Err(fs_error("readFile", own, None)(err)),
    }
}

/// Whether the instance keeps databases of its own: at least one that is not the shared one, and none
/// that is still linked to it (see [release_database_links]).
#[cfg(windows)]
pub(super) fn keeps_own_databases(shared: &Path, effective: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(effective) else {
        return false;
    };
    let mut own = false;
    for name in entries.flatten().map(|entry| entry.file_name()) {
        let (path, target) = (effective.join(&name), shared.join(&name));
        let database = name
            .to_string_lossy()
            .to_ascii_lowercase()
            .ends_with(".sqlite")
            && std::fs::metadata(&path).is_ok_and(|meta| meta.is_file() && meta.len() > 0);
        if !database {
            continue;
        }
        let linked = match WindowsOps.link_state(&path) {
            Ok(LinkState::Symlink {
                target: existing, ..
            }) => WindowsOps.paths_match(&absolute(&effective.join(existing)), &target),
            _ => private_fs::same_file_identity(&path, &target).unwrap_or(true),
        };
        if linked {
            return false;
        }
        own = true;
    }
    own
}

/// Unix strict symlink path (exact v1 `ensureSymlink` semantics).
fn ensure_strict_symlink(
    shared: &Path,
    effective: &Path,
    name: &str,
    ops: &dyn OverlayOps,
) -> Result<bool, HomeLayoutError> {
    let ci = ops.case_insensitive();
    let target = shared.join(name);
    let link = effective.join(name);
    let create = || {
        ops.create_file_symlink(&target, &link)
            .map_err(fs_error("symlink", &link, Some(&target)))
    };
    let state = ops.link_state(&link)?;
    match &state {
        LinkState::Missing => create()?,
        LinkState::Symlink {
            target: existing, ..
        } => {
            let parent = link.parent().unwrap_or(effective);
            if !ops.paths_match(&absolute(&parent.join(existing)), &target) {
                ops.remove_link(&link, &state)
                    .map_err(fs_error("remove", &link, None))?;
                create()?;
            }
        }
        _ => {
            if !is_replaceable_runtime_entry(name, ci) {
                return Err(HomeLayoutError::EntryConflict {
                    entry: name.into(),
                    link,
                });
            }
            if name_matches(name, "thread-writer-locks", ci) && has_live_thread_locks(&link)? {
                return Ok(true);
            }
            remove_replaceable(&link, &state, ops)?;
            create()?;
        }
    }
    Ok(false)
}

/// Fallback-capable materialization (Windows and simulated no-symlink tests).
fn ensure_fallback_entry(
    shared: &Path,
    effective: &Path,
    name: &str,
    manifest: &mut OverlayManifest,
    ops: &dyn OverlayOps,
) -> Result<bool, HomeLayoutError> {
    let target = shared.join(name);
    let sym_meta = match std::fs::symlink_metadata(&target) {
        Ok(meta) => meta,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(fs_error("readLink", &target, None)(err)),
    };
    let target_is_link = private_fs::is_link_or_reparse_point(&sym_meta);
    let is_dir = if target_is_link {
        match std::fs::metadata(&target) {
            Ok(meta) => meta.is_dir(),
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                // Dangling directory symlinks can still be linked; dangling file symlinks cannot
                // be copied without a target, so skip them instead of blocking account startup.
                if is_directory_symlink_meta(&sym_meta) {
                    true
                } else {
                    return Ok(false);
                }
            }
            Err(err) => return Err(fs_error("readLink", &target, None)(err)),
        }
    } else {
        sym_meta.is_dir()
    };
    if is_dir {
        ensure_dir_overlay(shared, effective, name, manifest, ops)
    } else {
        ensure_file_overlay(shared, effective, name, target_is_link, manifest, ops)?;
        Ok(false)
    }
}

fn ensure_dir_overlay(
    shared: &Path,
    effective: &Path,
    name: &str,
    manifest: &mut OverlayManifest,
    ops: &dyn OverlayOps,
) -> Result<bool, HomeLayoutError> {
    let ci = ops.case_insensitive();
    let target = shared.join(name);
    let link = effective.join(name);
    manifest.entries.remove(&manifest_key(name, ci));
    let create = || {
        ops.create_dir_link(&target, &link).map_err(|source| {
            if is_link_refused_error(&source) {
                HomeLayoutError::DirectoryLinkRefused {
                    entry: name.into(),
                    link: link.clone(),
                    source,
                }
            } else {
                fs_error("linkDirectory", &link, Some(&target))(source)
            }
        })
    };
    let state = ops.link_state(&link)?;
    match &state {
        LinkState::Missing => create()?,
        LinkState::Junction(existing) => {
            if !ops.paths_match(existing, &target) {
                ops.remove_link(&link, &state)
                    .map_err(fs_error("remove", &link, None))?;
                create()?;
            }
        }
        LinkState::Symlink {
            target: existing, ..
        } => {
            let parent = link.parent().unwrap_or(effective);
            if !ops.paths_match(&absolute(&parent.join(existing)), &target)
                || !ops.opens_as(&state, true)
            {
                ops.remove_link(&link, &state)
                    .map_err(fs_error("remove", &link, None))?;
                create()?;
            }
        }
        LinkState::PlainDir
        | LinkState::PlainFile
        | LinkState::OtherReparsePoint
        | LinkState::Other => {
            if matches!(state, LinkState::PlainDir)
                && is_state_entry(&WINDOWS_STATE_DIRECTORIES, name)
            {
                return Ok(false);
            }
            if !is_replaceable_runtime_entry(name, ci) {
                return Err(HomeLayoutError::EntryConflict {
                    entry: name.into(),
                    link,
                });
            }
            if name_matches(name, "thread-writer-locks", ci)
                && matches!(state, LinkState::PlainDir)
                && has_live_thread_locks(&link)?
            {
                return Ok(true);
            }
            remove_replaceable(&link, &state, ops)?;
            create()?;
        }
    }
    Ok(false)
}

fn ensure_file_overlay(
    shared: &Path,
    effective: &Path,
    name: &str,
    target_is_link: bool,
    manifest: &mut OverlayManifest,
    ops: &dyn OverlayOps,
) -> Result<(), HomeLayoutError> {
    let ci = ops.case_insensitive();
    let key = manifest_key(name, ci);
    let target = shared.join(name);
    let link = effective.join(name);
    let state = ops.link_state(&link)?;
    match &state {
        LinkState::Missing => {
            let entry =
                publish_file_entry(effective, &target, &link, name, target_is_link, true, ops)?;
            update_manifest_entry(manifest, &key, entry);
        }
        LinkState::Symlink {
            target: existing, ..
        } => {
            let parent = link.parent().unwrap_or(effective);
            if ops.paths_match(&absolute(&parent.join(existing)), &target)
                && ops.opens_as(&state, false)
            {
                manifest.entries.remove(&key);
            } else {
                ops.remove_link(&link, &state)
                    .map_err(fs_error("remove", &link, None))?;
                let entry =
                    publish_file_entry(effective, &target, &link, name, target_is_link, true, ops)?;
                update_manifest_entry(manifest, &key, entry);
            }
        }
        LinkState::PlainFile => {
            if !target_is_link
                && private_fs::same_file_identity(&link, &target).map_err(fs_error(
                    "readLink",
                    &link,
                    Some(&target),
                ))?
            {
                let sha256 = sha256_file(&link).map_err(fs_error("readFile", &link, None))?;
                manifest.entries.insert(
                    key,
                    ManagedEntry {
                        kind: ManagedKind::HardLink,
                        sha256,
                        filename: Some(name.to_string()),
                    },
                );
                return Ok(());
            }
            if is_replaceable_runtime_entry(name, ci) {
                std::fs::remove_file(&link).map_err(fs_error("remove", &link, None))?;
                let entry =
                    publish_file_entry(effective, &target, &link, name, target_is_link, true, ops)?;
                update_manifest_entry(manifest, &key, entry);
                return Ok(());
            }
            let Some(recorded) = manifest.entries.get(&key).cloned() else {
                if is_state_entry(&WINDOWS_STATE_FILES, name) {
                    return Ok(());
                }
                return Err(HomeLayoutError::EntryConflict {
                    entry: name.into(),
                    link,
                });
            };
            if recorded.kind == ManagedKind::Detached {
                return Ok(());
            }
            let current_link_hash =
                sha256_file(&link).map_err(fs_error("readFile", &link, None))?;
            let current_target_hash =
                sha256_file(&target).map_err(fs_error("readFile", &target, None))?;
            match recorded.kind {
                ManagedKind::HardLink => {
                    // A hard link was shared state: if `shared` changed (including in-place edit
                    // followed by atomic replace), re-link to `shared`. Only detach if `shared`
                    // stayed unchanged while `effective` diverged via a local atomic edit.
                    if current_target_hash == recorded.sha256
                        && current_link_hash != recorded.sha256
                    {
                        manifest.entries.insert(
                            key,
                            ManagedEntry {
                                kind: ManagedKind::Detached,
                                sha256: current_link_hash,
                                filename: Some(name.to_string()),
                            },
                        );
                        return Ok(());
                    }
                }
                ManagedKind::Copy => {
                    if current_link_hash != recorded.sha256 {
                        manifest.entries.insert(
                            key,
                            ManagedEntry {
                                kind: ManagedKind::Detached,
                                sha256: current_link_hash,
                                filename: Some(name.to_string()),
                            },
                        );
                        return Ok(());
                    }
                    if current_target_hash == recorded.sha256 {
                        return Ok(());
                    }
                }
                ManagedKind::Detached => return Ok(()),
            }
            let entry =
                publish_file_entry(effective, &target, &link, name, target_is_link, false, ops)?;
            update_manifest_entry(manifest, &key, entry);
        }
        // The shared entry was a folder when it was linked. Only the link goes.
        LinkState::Junction(_) => {
            ops.remove_link(&link, &state)
                .map_err(fs_error("remove", &link, None))?;
            let entry =
                publish_file_entry(effective, &target, &link, name, target_is_link, true, ops)?;
            update_manifest_entry(manifest, &key, entry);
        }
        LinkState::OtherReparsePoint | LinkState::PlainDir | LinkState::Other => {
            if !is_replaceable_runtime_entry(name, ci) {
                return Err(HomeLayoutError::EntryConflict {
                    entry: name.into(),
                    link,
                });
            }
            remove_replaceable(&link, &state, ops)?;
            let entry =
                publish_file_entry(effective, &target, &link, name, target_is_link, true, ops)?;
            update_manifest_entry(manifest, &key, entry);
        }
    }
    Ok(())
}

fn update_manifest_entry(manifest: &mut OverlayManifest, key: &str, entry: Option<ManagedEntry>) {
    match entry {
        Some(managed) => {
            manifest.entries.insert(key.to_string(), managed);
        }
        None => {
            manifest.entries.remove(key);
        }
    }
}

fn publish_file_entry(
    effective: &Path,
    target: &Path,
    link: &Path,
    name: &str,
    target_is_link: bool,
    try_symlink: bool,
    ops: &dyn OverlayOps,
) -> Result<Option<ManagedEntry>, HomeLayoutError> {
    if try_symlink {
        match ops.create_file_symlink(target, link) {
            Ok(()) => return Ok(None),
            Err(err) if is_symlink_fallback_error(&err) => {}
            Err(err) => return Err(fs_error("symlink", link, Some(target))(err)),
        }
    }
    if !target_is_link && let Some(sha256) = try_atomic_hard_link(effective, target, link, ops)? {
        return Ok(Some(ManagedEntry {
            kind: ManagedKind::HardLink,
            sha256,
            filename: Some(name.to_string()),
        }));
    }
    let sha256 = atomic_private_copy(effective, target, link)?;
    Ok(Some(ManagedEntry {
        kind: ManagedKind::Copy,
        sha256,
        filename: Some(name.to_string()),
    }))
}

fn cleanup_stale_manifest_entries(
    effective: &Path,
    active_entries: &[String],
    manifest: &mut OverlayManifest,
    ops: &dyn OverlayOps,
) -> Result<(), HomeLayoutError> {
    let ci = ops.case_insensitive();
    let stale: Vec<(String, ManagedEntry)> = manifest
        .entries
        .iter()
        .filter(|(key, entry)| {
            let name = entry_filename(key, entry);
            // [release_database_links] decides about databases.
            !is_database_file(name) && !active_entries.iter().any(|a| name_matches(a, name, ci))
        })
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    for (key, recorded) in stale {
        manifest.entries.remove(&key);
        let name = entry_filename(&key, &recorded);
        if is_excluded_entry(name, ci) || recorded.kind == ManagedKind::Detached {
            continue;
        }
        let path = effective.join(name);
        if matches!(ops.link_state(&path)?, LinkState::PlainFile) {
            let should_remove = match recorded.kind {
                // Hard links were shared state: removing them when `shared` deletes the source
                // avoids leaving an orphan that would cause EntryConflict if recreated later.
                ManagedKind::HardLink => true,
                ManagedKind::Copy => sha256_file(&path).is_ok_and(|h| h == recorded.sha256),
                ManagedKind::Detached => false,
            };
            if should_remove {
                std::fs::remove_file(&path).map_err(fs_error("remove", &path, None))?;
            }
        }
    }
    Ok(())
}

fn has_live_thread_locks(link: &Path) -> Result<bool, HomeLayoutError> {
    let read_error = |source: io::Error| HomeLayoutError::FileSystem {
        operation: "readDirectory",
        path: link.to_path_buf(),
        target: None,
        source,
    };
    let mut live = false;
    for entry in std::fs::read_dir(link).map_err(read_error)? {
        let name = entry.map_err(read_error)?.file_name();
        let name = name.to_string_lossy();
        if name.ends_with(".lock") && name != ".coordination.lock" {
            live = true;
        }
    }
    Ok(live)
}

fn remove_replaceable(
    link: &Path,
    state: &LinkState,
    ops: &dyn OverlayOps,
) -> Result<(), HomeLayoutError> {
    let result = match state {
        LinkState::Symlink { .. } | LinkState::Junction(_) => ops.remove_link(link, state),
        LinkState::OtherReparsePoint => {
            std::fs::remove_dir(link).or_else(|_| std::fs::remove_file(link))
        }
        LinkState::PlainDir => std::fs::remove_dir_all(link),
        LinkState::PlainFile => std::fs::remove_file(link),
        LinkState::Other => std::fs::remove_file(link).or_else(|_| std::fs::remove_dir_all(link)),
        LinkState::Missing => Ok(()),
    };
    result.map_err(fs_error("remove", link, None))
}
