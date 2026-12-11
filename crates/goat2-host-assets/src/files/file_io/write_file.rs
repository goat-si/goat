//! Writing workspace files: target resolution, version checks and atomic replacement.

use super::*;

pub(super) struct WriteTarget {
    pub(super) relative: String,
    pub(super) real_root: PathBuf,
    pub(super) segments: Vec<std::ffi::OsString>,
    pub(super) real_target: PathBuf,
}

// Test seam: runs on the resolving thread between a failed resolve and the look that tells a missing
// entry from a dangling link, so a test can publish the entry in exactly that window.
#[cfg(test)]
pub(crate) type MissingHook = Box<dyn Fn(&Path)>;
#[cfg(test)]
thread_local! {
    pub(crate) static AFTER_MISSING: std::cell::RefCell<Option<MissingHook>> =
        const { std::cell::RefCell::new(None) };
}

/// v1 `resolveWriteTarget` (:571-650): workspace-relative only; existing ancestors resolved, a
/// dangling link refused; outside the workspace or inside a Git folder (resolved or as named) is
/// refused.
pub(super) fn resolve_write_target(cwd: &str, requested: &str) -> Outcome<WriteTarget> {
    resolve_write_target_on(cwd, requested, cfg!(windows))
}

/// On Windows, whether a segment of `path` is an MS-DOS device name (see
/// [goat2_thread_store::is_windows_reserved_device_name]): Win32 turns such a path into the device
/// itself, so it never names a file in the workspace. Elsewhere these are ordinary names.
pub(super) fn names_dos_device(path: &Path, windows: bool) -> bool {
    windows
        && path.components().any(|c| match c {
            Component::Normal(name) => {
                goat2_thread_store::is_windows_reserved_device_name(&name.to_string_lossy())
            }
            _ => false,
        })
}

/// [resolve_write_target] with the host's platform as a parameter, so tests on any host drive the
/// Windows rules.
pub(super) fn resolve_write_target_on(
    cwd: &str,
    requested: &str,
    windows: bool,
) -> Outcome<WriteTarget> {
    // Windows opens a device name (NUL.txt, sub\con) as the device in every folder, so the save
    // would report success and write nothing (fuck-powershell case reserved-dos-device-names).
    if names_dos_device(Path::new(requested), windows) {
        return Err(FileFailure::PathNotFile);
    }
    let root = paths::normalize_root(cwd).map_err(|_| FileFailure::OperationFailed)?;
    let (absolute, relative) = paths::resolve_within_root(&root, requested)
        .ok_or(FileFailure::WorkspacePathOutsideRoot)?;
    let real_root = fs::canonicalize(&root).or_else(failed)?;
    let segments: Vec<std::ffi::OsString> = absolute
        .strip_prefix(&root)
        .map_err(|_| FileFailure::WorkspacePathOutsideRoot)?
        .components()
        .map(|c| c.as_os_str().to_owned())
        .collect();
    let mut real_target = None;
    for depth in (1..=segments.len()).rev() {
        let candidate: PathBuf = segments[..depth]
            .iter()
            .fold(real_root.clone(), |p, s| p.join(s));
        match fs::canonicalize(&candidate) {
            Ok(real) => {
                real_target = Some(segments[depth..].iter().fold(real, |p, s| p.join(s)));
                break;
            }
            // Only a missing entry is skipped; one that exists but cannot resolve is a dangling link.
            // An entry that appeared after the failed resolve (another save publishing it, P5-S load
            // proof) is resolved once more rather than refused as a dangling link.
            Err(e) if not_found(&e) => {
                #[cfg(test)]
                AFTER_MISSING.with(|hook| {
                    if let Some(hook) = hook.borrow().as_ref() {
                        hook(&candidate);
                    }
                });
                match fs::symlink_metadata(&candidate) {
                    Err(_) => {}
                    Ok(_) => match fs::canonicalize(&candidate) {
                        Ok(real) => {
                            real_target =
                                Some(segments[depth..].iter().fold(real, |p, s| p.join(s)));
                            break;
                        }
                        // Gone again: missing after all.
                        Err(again)
                            if not_found(&again) && fs::symlink_metadata(&candidate).is_err() => {}
                        Err(_) => return failed(e),
                    },
                }
            }
            Err(e) => return failed(e),
        }
    }
    let real_target =
        real_target.unwrap_or_else(|| segments.iter().fold(real_root.clone(), |p, s| p.join(s)));
    // The path as named is checked too: a `.git/config` link resolves the `.git` away.
    let named = segments.iter().fold(real_root.clone(), |p, s| p.join(s));
    if !inside(&real_root, &real_target)
        || real_target == real_root
        || in_git_folder(&real_target)
        || in_git_folder(&named)
    {
        return Err(FileFailure::ResolvedPathOutsideRoot);
    }
    Ok(WriteTarget {
        relative,
        real_root,
        segments,
        real_target,
    })
}

/// v1 `KnownWorkspaces.contains` (KnownWorkspaces.ts): `cwd` resolves inside one of `known`
/// (missing roots keep their lexical path; a filesystem root grants nothing).
pub fn known_workspace(cwd: &str, known: &[PathBuf]) -> bool {
    let Some(real) = canonical_workspace_cwd(cwd) else {
        return false;
    };
    known.iter().any(|candidate| {
        canonical_known_root(candidate)
            .is_some_and(|resolved| inside_known_root(&real, std::slice::from_ref(&resolved)))
    })
}

/// The disk half of [known_workspace] for the folder asked about: its canonical path, `None`
/// when it is not an existing absolute folder. Blocking (callers bound it, fs_gate).
pub fn canonical_workspace_cwd(cwd: &str) -> Option<PathBuf> {
    let root = paths::normalize_root(cwd).ok()?;
    fs::canonicalize(&root).ok()
}

/// The disk half of [known_workspace] for one known root: canonical, else its lexical path (a
/// missing root); `None` for a relative one. Blocking (callers bound it, fs_gate).
pub fn canonical_known_root(candidate: &Path) -> Option<PathBuf> {
    if !candidate.is_absolute() {
        return None;
    }
    Some(fs::canonicalize(candidate).unwrap_or_else(|_| paths::lexical(candidate)))
}

/// The pure half of [known_workspace]: whether the canonical `real` lies inside one of the
/// resolved roots (a filesystem root grants nothing).
pub fn inside_known_root(real: &Path, resolved: &[PathBuf]) -> bool {
    resolved
        .iter()
        .any(|root| root.parent().is_some() && inside(root, real))
}

/// The workspace-relative name a save reports, worked out from the requested path alone, as
/// [paths::resolve_within_root] names it: `./b`, `a/../b` and `b/` all report `b`.
pub fn relative_display(requested: &str) -> String {
    let mut parts: Vec<String> = Vec::new();
    for component in Path::new(requested).components() {
        match component {
            Component::Normal(name) => parts.push(name.to_string_lossy().into_owned()),
            Component::ParentDir => {
                parts.pop();
            }
            _ => {}
        }
    }
    parts.join("/")
}

/// v1 `writeLocks` (KeyedLock): one writer per canonical file at a time.
pub(super) fn write_lock(path: &Path) -> Arc<Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<PathBuf, std::sync::Weak<Mutex<()>>>>> = OnceLock::new();
    let mut locks = LOCKS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    locks.retain(|_, weak| weak.strong_count() > 0);
    if let Some(lock) = locks.get(path).and_then(std::sync::Weak::upgrade) {
        return lock;
    }
    let lock = Arc::new(Mutex::new(()));
    locks.insert(path.to_path_buf(), Arc::downgrade(&lock));
    lock
}

/// v1 `writeFile` (:652-738) text handling: a known format is written back the same way (BOM,
/// line endings); a non-UTF-8 or mixed format cannot be.
pub(super) fn encode(contents: &str, format: Option<&WorkspaceTextFormat>) -> Outcome<Vec<u8>> {
    let Some(format) = format else {
        return Ok(contents.as_bytes().to_vec());
    };
    if format.encoding != WorkspaceTextEncoding::Utf8
        || !matches!(
            format.line_ending,
            WorkspaceLineEnding::Lf | WorkspaceLineEnding::Crlf | WorkspaceLineEnding::Cr
        )
    {
        return Err(FileFailure::UnsupportedTextFormat);
    }
    let normalized = contents.replace("\r\n", "\n").replace('\r', "\n");
    let body = match format.line_ending {
        WorkspaceLineEnding::Crlf => normalized.replace('\n', "\r\n"),
        WorkspaceLineEnding::Cr => normalized.replace('\n', "\r"),
        _ => normalized,
    };
    let mut bytes = Vec::with_capacity(body.len() + 3);
    if format.bom {
        bytes.extend_from_slice(BOM);
    }
    bytes.extend_from_slice(body.as_bytes());
    Ok(bytes)
}

/// Saves a workspace file (v1 `writeFile` + `prepareAtomicWorkspaceWrite`): staged beside the
/// target and published with one rename, so a reader never sees half a file. With
/// `expected_version` the file must still have it (`changed_on_disk` / `deleted_on_disk`).
pub fn write(
    cwd: &str,
    requested: &str,
    contents: &str,
    expected_version: Option<&str>,
    format: Option<&WorkspaceTextFormat>,
) -> Outcome<WorkspaceFileWritten> {
    save(cwd, requested, contents, expected_version, format, false)
}

/// Creates a workspace file that must not exist yet (v1 createOnly, atomicWorkspaceWrite.ts:233,
/// :297-304; MCP workspace.write with no expected version): an existing file, or one another
/// writer creates first, is changed_on_disk and keeps its bytes. Published with a hard link, which
/// fails atomically when the name is taken, instead of a rename, which would replace it.
pub fn create(
    cwd: &str,
    requested: &str,
    contents: &str,
    format: Option<&WorkspaceTextFormat>,
) -> Outcome<WorkspaceFileWritten> {
    save(cwd, requested, contents, None, format, true)
}

pub(super) fn save(
    cwd: &str,
    requested: &str,
    contents: &str,
    expected_version: Option<&str>,
    format: Option<&WorkspaceTextFormat>,
    create_only: bool,
) -> Outcome<WorkspaceFileWritten> {
    let target = resolve_write_target(cwd, requested)?;
    let lock = write_lock(&target.real_target);
    let _held = lock.lock().unwrap_or_else(|e| e.into_inner());
    let current = resolve_write_target(cwd, requested)?;
    if current.real_target != target.real_target {
        return Err(FileFailure::ChangedOnDisk);
    }
    let bytes = encode(contents, format)?;
    if bytes.len() > limits::WORKSPACE_FILE_CONTENTS_MAX_BYTES {
        return Err(FileFailure::UnsupportedTextFormat);
    }
    atomic_write(&target, &bytes, expected_version, create_only)?;
    Ok(WorkspaceFileWritten {
        relative_path: target.relative,
        version: Some(version_of(&bytes)),
    })
}

/// v1 `assertVersion` (atomicWorkspaceWrite.ts:60-96).
/// `open` opens the destination: on Unix through held descriptors without following links, so the
/// version is read from the file the save will replace (P5-M write review), elsewhere by its path.
/// It is called again afterwards to check the file there is still the one read.
pub(super) fn assert_version(open: &dyn Fn() -> io::Result<File>, expected: &str) -> Outcome<()> {
    // A link (or a non-folder) on the way: the file there is not the one that was read.
    let swapped = |e: &io::Error| {
        cfg!(unix)
            && e.raw_os_error()
                .is_some_and(|c| c == libc_eloop() || c == libc_enotdir())
    };
    let mut file = match open() {
        Ok(file) => file,
        Err(e) if not_found(&e) => return Err(FileFailure::DeletedOnDisk),
        Err(e) if swapped(&e) => return Err(FileFailure::ChangedOnDisk),
        Err(e) => return failed(e),
    };
    let before = file.metadata().or_else(failed)?;
    if !before.is_file() || before.len() > READ_MAX_BYTES {
        return Err(FileFailure::ChangedOnDisk);
    }
    let mut bytes = vec![0u8; before.len() as usize + 1];
    let got = read_up_to(&mut file, &mut bytes).or_else(failed)?;
    let after = file.metadata().or_else(failed)?;
    let current = match open().and_then(|f| f.metadata()) {
        Ok(m) => m,
        Err(e) if not_found(&e) => return Err(FileFailure::DeletedOnDisk),
        Err(e) if swapped(&e) => return Err(FileFailure::ChangedOnDisk),
        Err(e) => return failed(e),
    };
    if before.len() != got as u64
        || !same_file_state(&before, &after)
        || !same_identity(&after, &current)
        || !same_file_state(&after, &current)
        || version_of(&bytes[..got]) != expected
    {
        return Err(FileFailure::ChangedOnDisk);
    }
    Ok(())
}

#[cfg(unix)]
pub(super) fn same_identity(a: &fs::Metadata, b: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    a.dev() == b.dev() && a.ino() == b.ino()
}
#[cfg(not(unix))]
pub(super) fn same_identity(_: &fs::Metadata, _: &fs::Metadata) -> bool {
    true
}

/// v1 `prepareAtomicWorkspaceWrite` + publish (atomicWorkspaceWrite.ts:124-308).
pub(super) fn atomic_write(
    target: &WriteTarget,
    bytes: &[u8],
    expected_version: Option<&str>,
    create_only: bool,
) -> Outcome<()> {
    let real_root = &target.real_root;
    let canonical = |p: &Path| -> Outcome<PathBuf> {
        let real = fs::canonicalize(p).or_else(failed)?;
        if inside(real_root, &real) {
            Ok(real)
        } else {
            Err(FileFailure::ResolvedPathOutsideRoot)
        }
    };
    // The root held once for the whole save, walked from `/` without links (review on 0b8e879b3).
    #[cfg(unix)]
    let held_root = crate::files::anchored::open_root(real_root).or_else(failed)?;
    // Deletion is detected before any missing parent folder is made.
    if let Some(expected) = expected_version {
        let named = target
            .segments
            .iter()
            .fold(real_root.clone(), |p, s| p.join(s));
        let guarded = match fs::canonicalize(&named) {
            Ok(real) => real,
            Err(e) if not_found(&e) => return Err(FileFailure::DeletedOnDisk),
            Err(e) => return failed(e),
        };
        if !inside(real_root, &guarded) {
            return Err(FileFailure::ResolvedPathOutsideRoot);
        }
        #[cfg(unix)]
        {
            let relative = guarded
                .strip_prefix(real_root)
                .map_err(|_| FileFailure::ResolvedPathOutsideRoot)?;
            assert_version(
                &|| crate::files::anchored::open_file_in(&held_root, relative),
                expected,
            )?;
        }
        #[cfg(not(unix))]
        assert_version(&|| open_read(&guarded), expected)?;
    }
    // The folder at `dir` (canonical, inside the root) opened from the root's descriptor without
    // following links (Unix): every create, link and rename below happens relative to it, so a
    // folder swapped for a link after a check cannot send them outside (review on 2a5a534cc). The
    // root is held once, walked from `/` without links (review on 0b8e879b3).
    #[cfg(unix)]
    let anchor = |dir: &Path| -> Outcome<std::os::fd::OwnedFd> {
        let relative = dir
            .strip_prefix(real_root)
            .map_err(|_| FileFailure::ResolvedPathOutsideRoot)?;
        crate::files::anchored::open_dir_in(&held_root, relative).or_else(failed)
    };
    // One folder at a time: a recursive create on an unchecked suffix could leave the root through
    // a link.
    let (basename, folders) = target
        .segments
        .split_last()
        .ok_or(FileFailure::WorkspacePathOutsideRoot)?;
    let mut parent = real_root.clone();
    for folder in folders {
        let candidate = parent.join(folder);
        #[cfg(unix)]
        let made = crate::files::anchored::mkdir_at(&anchor(&parent)?, folder);
        #[cfg(not(unix))]
        let made = fs::create_dir(&candidate);
        match made {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return failed(e),
        }
        parent = canonical(&candidate)?;
    }
    let mut destination = parent.join(basename);
    let existing_link = match fs::symlink_metadata(&destination) {
        Ok(m) => Some(m),
        Err(e) if not_found(&e) => None,
        Err(e) => return failed(e),
    };
    // A valid file alias is kept; a dangling link is never treated as a missing file.
    if existing_link.is_some() {
        destination = canonical(&destination)?;
    }
    let parent = destination
        .parent()
        .ok_or(FileFailure::OperationFailed)?
        .to_path_buf();
    let existing = match existing_link {
        Some(_) => Some(fs::metadata(&destination).or_else(failed)?),
        None => None,
    };
    // v1 :233: a create finds the name taken before staging anything.
    if create_only && existing_link.is_some() {
        return Err(FileFailure::ChangedOnDisk);
    }
    if existing.as_ref().is_some_and(|m| !m.is_file()) {
        return Err(FileFailure::PathNotFile);
    }
    if existing
        .as_ref()
        .is_some_and(|m| m.permissions().readonly())
    {
        return Err(FileFailure::OperationFailed);
    }
    // Staging names stay short even when the destination is near NAME_MAX.
    let temporary_name = std::ffi::OsString::from(format!(".goat.{}.tmp", uuid::Uuid::new_v4()));
    let temporary = parent.join(&temporary_name);
    #[cfg(unix)]
    let destination_name = destination
        .file_name()
        .ok_or(FileFailure::OperationFailed)?
        .to_owned();
    #[cfg(unix)]
    let parent_dir = anchor(&parent)?;
    #[cfg(unix)]
    let staged = {
        use std::os::unix::fs::PermissionsExt;
        crate::files::anchored::create_new_at(
            &parent_dir,
            &temporary_name,
            existing
                .as_ref()
                .map_or(0o666, |m| m.permissions().mode() & 0o7777),
        )
        .or_else(failed)?
    };
    #[cfg(not(unix))]
    let staged = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .or_else(failed)?;
    // The name in the held folder is still the staged file (same inode, never a link).
    #[cfg(unix)]
    let ours = {
        use std::os::unix::fs::MetadataExt;
        let staged_id = staged.metadata().or_else(failed)?;
        let (dev, ino) = (staged_id.dev(), staged_id.ino());
        let parent_dir = &parent_dir;
        move |name: &std::ffi::OsStr| {
            crate::files::anchored::identity_at(parent_dir, name)
                .is_ok_and(|(d, i, regular)| regular && d == dev && i == ino)
        }
    };
    // The held folder is still the one at its checked path, walked afresh from `/`: a folder moved
    // out of the workspace (a link or another folder left in its place) fails this.
    #[cfg(unix)]
    let still_inside = || -> Outcome<()> {
        let relative = parent
            .strip_prefix(real_root)
            .map_err(|_| FileFailure::ResolvedPathOutsideRoot)?;
        match crate::files::anchored::open_dir_under(real_root, relative) {
            Ok(now) if crate::files::anchored::same_folder(&now, &parent_dir).unwrap_or(false) => {
                Ok(())
            }
            _ => Err(FileFailure::ResolvedPathOutsideRoot),
        }
    };
    // Only ever removes the staged file: a name taken over by someone else is left alone.
    let cleanup = || {
        #[cfg(unix)]
        if ours(&temporary_name) {
            let _ = crate::files::anchored::unlink_at(&parent_dir, &temporary_name);
        }
        #[cfg(not(unix))]
        let _ = fs::remove_file(&temporary);
    };
    let result = (|mut staged: File| -> Outcome<()> {
        let identity = staged.metadata().or_else(failed)?;
        let validate = || -> Outcome<()> {
            // The staged name in the held folder is still the file written (never a link).
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                let (dev, ino, regular) =
                    crate::files::anchored::identity_at(&parent_dir, &temporary_name)
                        .or_else(failed)?;
                if !regular || dev != identity.dev() || ino != identity.ino() {
                    return Err(FileFailure::OperationFailed);
                }
            }
            let real_parent = canonical(&parent)?;
            let real_temporary = canonical(&temporary)?;
            let current = fs::symlink_metadata(&temporary).or_else(failed)?;
            if real_parent != parent
                || real_temporary != temporary
                || !current.is_file()
                || !same_identity(&current, &identity)
            {
                return Err(FileFailure::OperationFailed);
            }
            Ok(())
        };
        validate()?;
        staged.write_all(bytes).or_else(failed)?;
        // Writing can clear set-id bits on POSIX: restore the existing mode, whatever the umask.
        #[cfg(unix)]
        if let Some(existing) = &existing {
            staged
                .set_permissions(existing.permissions())
                .or_else(failed)?;
        }
        staged.sync_all().or_else(failed)?;
        // Closed before the rename: Windows cannot rename an open file.
        drop(staged);
        validate()?;
        #[cfg(test)]
        publish_hook::run(&destination, publish_hook::Stage::Version);
        if let Some(expected) = expected_version {
            #[cfg(unix)]
            assert_version(
                &|| crate::files::anchored::open_file_at(&parent_dir, &destination_name),
                expected,
            )?;
            #[cfg(not(unix))]
            assert_version(&|| open_read(&destination), expected)?;
        }
        #[cfg(test)]
        publish_hook::run(&destination, publish_hook::Stage::Before);
        #[cfg(unix)]
        return publish_held(PublishHeld {
            parent_dir: &parent_dir,
            temporary_name: &temporary_name,
            destination_name: &destination_name,
            create_only,
            replaces: existing.is_some(),
            still_inside: &still_inside,
            ours: &ours,
            #[cfg(test)]
            destination: &destination,
        });
        #[cfg(not(unix))]
        if create_only {
            // v1 :298-303: a link, never a rename, so a file created meanwhile is not replaced.
            return match fs::hard_link(&temporary, &destination) {
                Ok(()) => {
                    cleanup();
                    Ok(())
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    Err(FileFailure::ChangedOnDisk)
                }
                Err(e) => failed(e),
            };
        }
        #[cfg(not(unix))]
        fs::rename(&temporary, &destination).or_else(failed)
    })(staged);
    if result.is_err() {
        cleanup();
    }
    result
}

/// What [publish_held] needs from [atomic_write].
#[cfg(unix)]
pub(super) struct PublishHeld<'a> {
    parent_dir: &'a std::os::fd::OwnedFd,
    temporary_name: &'a std::ffi::OsStr,
    destination_name: &'a std::ffi::OsStr,
    create_only: bool,
    replaces: bool,
    still_inside: &'a dyn Fn() -> Outcome<()>,
    ours: &'a dyn Fn(&std::ffi::OsStr) -> bool,
    #[cfg(test)]
    destination: &'a Path,
}

/// Publishes the staged file inside the held parent folder (Unix; reviews on 2a5a534cc and
/// 0b8e879b3). The folder is checked to still be at its path just before and just after: a folder
/// moved out of the workspace in between gets nothing. A create links (never replaces) and, if the
/// folder moved, removes its link only while the name is still its file. A save over an existing
/// file exchanges the two in one step, so if the folder moved the exchange is undone and the old
/// bytes are back; where the filesystem cannot exchange, it renames (the old bytes are then gone,
/// and the new ones stay). A save to a new name renames and, if the folder moved, removes its file.
/// A move after the last check is the same as one after the save finished.
#[cfg(unix)]
pub(super) fn publish_held(p: PublishHeld<'_>) -> Outcome<()> {
    use crate::files::anchored::{exchange_at, link_at, rename_at, unlink_at};
    let after = || {
        #[cfg(test)]
        publish_hook::run(p.destination, publish_hook::Stage::After);
    };
    (p.still_inside)()?;
    let undo_new = |failure: FileFailure| -> Outcome<()> {
        if (p.ours)(p.destination_name) {
            let _ = unlink_at(p.parent_dir, p.destination_name);
        }
        Err(failure)
    };
    if p.create_only {
        // v1 :298-303: a link, never a rename, so a file created meanwhile is not replaced.
        return match link_at(p.parent_dir, p.temporary_name, p.destination_name) {
            Ok(()) => {
                let _ = unlink_at(p.parent_dir, p.temporary_name);
                after();
                (p.still_inside)().or_else(undo_new)
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Err(FileFailure::ChangedOnDisk),
            Err(e) => failed(e),
        };
    }
    if p.replaces {
        match exchange_at(p.parent_dir, p.temporary_name, p.destination_name) {
            Ok(()) => {
                after();
                if let Err(failure) = (p.still_inside)() {
                    // Put the old file back; the new bytes return to the staging name for cleanup.
                    if (p.ours)(p.destination_name) {
                        let _ = exchange_at(p.parent_dir, p.temporary_name, p.destination_name);
                    }
                    return Err(failure);
                }
                // The staging name now holds the old file.
                let _ = unlink_at(p.parent_dir, p.temporary_name);
                return Ok(());
            }
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::Unsupported | io::ErrorKind::NotFound
                ) => {}
            Err(e) => return failed(e),
        }
    }
    // A failed rename keeps the old bytes: the destination is never removed first.
    rename_at(p.parent_dir, p.temporary_name, p.destination_name).or_else(failed)?;
    after();
    match (p.still_inside)() {
        Ok(()) => Ok(()),
        Err(failure) if p.replaces => Err(failure),
        Err(failure) => undo_new(failure),
    }
}
