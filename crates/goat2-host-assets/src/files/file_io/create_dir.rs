//! New folders: the Files tree's New folder inside a thread's workspace ([create_directory]) and Add
//! project's New folder under a folder it is browsing ([create_browsed_directory]). Neither replaces
//! anything: the last folder is made by one non-recursive create that fails when the name is taken.
//!
//! On Unix every folder is made relative to its parent, opened from a root held from `/` without
//! following links ([crate::files::anchored]). On Windows, which has no `openat`, each parent is held
//! open as itself (no reparse point followed, no delete sharing, so neither it nor a folder above it can
//! be renamed or removed while held) and its final path must be the folder that was checked before a
//! name is made in it ([pin]). Messages never carry a path.

use super::*;
use goat2_contracts::browse::DirectoryBrowseEntry;
use goat2_contracts::workspace_files::WorkspaceDirectoryCreated;
use goat2_contracts::{AgentSurfaceErrorCode, CommandError};

/// The longest folder name either New folder takes, in UTF-8 bytes (most file systems' limit).
pub const FOLDER_NAME_MAX_BYTES: usize = 255;

/// One plain folder name as both New folder actions take it: not empty, `.` or `..`, no
/// separator, no control character, no space at either end, at most [FOLDER_NAME_MAX_BYTES] bytes and
/// not a Git metadata name; on Windows also none of `<>:"|?*`, no trailing dot and no device name.
/// `windows` is the host's platform, a parameter so tests on any host drive the Windows rules.
pub fn valid_folder_name_on(name: &str, windows: bool) -> bool {
    if name.is_empty() || name.len() > FOLDER_NAME_MAX_BYTES || name == "." || name == ".." {
        return false;
    }
    if name.trim() != name
        || name
            .chars()
            .any(|c| c == '/' || c == '\\' || c.is_control())
    {
        return false;
    }
    if is_git_metadata_name(name) {
        return false;
    }
    !(windows
        && (name
            .chars()
            .any(|c| matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*'))
            || name.ends_with('.')
            || goat2_thread_store::is_windows_reserved_device_name(name)))
}

/// The plain names of a workspace-relative folder path (`a/b`, `./a/`; `\` separates too on
/// Windows), or why it is refused: an absolute or home path is outside the workspace, any other bad
/// segment (`..` included) is an invalid name.
fn folder_segments(requested: &str, windows: bool) -> Outcome<Vec<&str>> {
    let drive = requested.as_bytes().get(1) == Some(&b':');
    if requested.starts_with(['/', '\\', '~']) || drive || Path::new(requested).is_absolute() {
        return Err(FileFailure::WorkspacePathOutsideRoot);
    }
    let separators: &[char] = if windows { &['/', '\\'] } else { &['/'] };
    let segments: Vec<&str> = requested
        .split(separators)
        .filter(|segment| !segment.is_empty() && *segment != ".")
        .collect();
    if segments.is_empty()
        || segments
            .iter()
            .any(|segment| !valid_folder_name_on(segment, windows))
    {
        return Err(FileFailure::InvalidName);
    }
    Ok(segments)
}

/// Makes the folder `requested` (relative to the workspace `cwd`) and any missing folder on
/// the way. Refused: a bad name ([valid_folder_name_on]), a path outside the workspace or resolving
/// out of it, a Git folder (resolved or as named), the host's data folder `internal` outside its managed
/// worktrees, a taken last name (`already_exists`, a file or link included). Blocking.
pub fn create_directory(
    cwd: &str,
    requested: &str,
    internal: Option<&Path>,
) -> Outcome<WorkspaceDirectoryCreated> {
    create_directory_on(cwd, requested, internal, cfg!(windows))
}

pub(super) fn create_directory_on(
    cwd: &str,
    requested: &str,
    internal: Option<&Path>,
    windows: bool,
) -> Outcome<WorkspaceDirectoryCreated> {
    let segments = folder_segments(requested, windows)?;
    // A file on the way is a taken name, told apart before resolving (which cannot go through it).
    if let Ok(root) = paths::normalize_root(cwd) {
        let mut on_the_way = root;
        for segment in &segments[..segments.len() - 1] {
            on_the_way.push(segment);
            if fs::metadata(&on_the_way).is_ok_and(|m| !m.is_dir()) {
                return Err(FileFailure::AlreadyExists);
            }
        }
    }
    let target = write_file::resolve_write_target_on(cwd, requested, windows)?;
    let guard = InternalGuard::new(internal)?;
    if guard.is_blocked_resolved(&target.real_target) {
        return Err(FileFailure::ResolvedPathOutsideRoot);
    }
    let real_root = target.real_root.clone();
    // A folder may be made only in a folder outside the data folder or inside a managed worktree (never
    // in the data folder or its worktrees folder themselves).
    let may_make_in = |parent: &Path| {
        matches!(
            guard.place_with_scope(parent, None),
            InternalPlace::Outside | InternalPlace::Worktree
        )
    };
    // A folder on the way: canonical, still inside the workspace and outside Git.
    let checked = |path: &Path| -> Outcome<PathBuf> {
        let real = fs::canonicalize(path).or_else(failed)?;
        if !inside(&real_root, &real) || in_git_folder(&real) {
            return Err(FileFailure::ResolvedPathOutsideRoot);
        }
        if !fs::metadata(&real).or_else(failed)?.is_dir() {
            return Err(FileFailure::AlreadyExists);
        }
        Ok(real)
    };
    #[cfg(unix)]
    let held_root = crate::files::anchored::open_root(&real_root).or_else(failed)?;
    let make = |parent: &Path, name: &OsStr| -> io::Result<()> {
        #[cfg(unix)]
        {
            let relative = parent
                .strip_prefix(&real_root)
                .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
            let dir = crate::files::anchored::open_dir_in(&held_root, relative)?;
            crate::files::anchored::mkdir_at(&dir, name)
        }
        #[cfg(windows)]
        {
            let held = pin::pin(parent)?;
            let made = fs::create_dir(parent.join(name));
            drop(held);
            made
        }
        #[cfg(not(any(unix, windows)))]
        {
            fs::create_dir(parent.join(name))
        }
    };
    let (last, folders) = target
        .segments
        .split_last()
        .ok_or(FileFailure::WorkspacePathOutsideRoot)?;
    let mut parent = real_root.clone();
    for folder in folders {
        if fs::symlink_metadata(parent.join(folder)).is_err() && !may_make_in(&parent) {
            return Err(FileFailure::ResolvedPathOutsideRoot);
        }
        match make(&parent, folder) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return made_failed(e),
        }
        parent = checked(&parent.join(folder))?;
    }
    if !may_make_in(&parent) {
        return Err(FileFailure::ResolvedPathOutsideRoot);
    }
    match make(&parent, last) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            return Err(FileFailure::AlreadyExists);
        }
        Err(e) => return made_failed(e),
    }
    Ok(WorkspaceDirectoryCreated {
        relative_path: target.relative,
    })
}

fn made_failed<T>(e: io::Error) -> Outcome<T> {
    match e.kind() {
        io::ErrorKind::PermissionDenied => Err(FileFailure::PermissionDenied),
        _ => Err(FileFailure::OperationFailed),
    }
}

/// Why Add project's New folder was refused. Messages never carry the path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CreateDirectoryError {
    InvalidName,
    WindowsPathUnsupported,
    ParentNotAbsolute,
    ParentMissing,
    ParentNotDirectory,
    AlreadyExists,
    PermissionDenied,
    ProtectedLocation,
    Failed,
}

impl CreateDirectoryError {
    pub fn reason(self) -> &'static str {
        match self {
            Self::InvalidName => "invalid_name",
            Self::WindowsPathUnsupported => "windows_path_unsupported",
            Self::ParentNotAbsolute => "parent_not_absolute",
            Self::ParentMissing => "parent_missing",
            Self::ParentNotDirectory => "parent_not_directory",
            Self::AlreadyExists => "already_exists",
            Self::PermissionDenied => "permission_denied",
            Self::ProtectedLocation => "protected_location",
            Self::Failed => "create_directory_failed",
        }
    }

    pub fn to_command_error(self) -> CommandError {
        let (code, message) = match self {
            Self::InvalidName => (
                AgentSurfaceErrorCode::InvalidRequest,
                "The folder name is not valid.",
            ),
            Self::WindowsPathUnsupported => (
                AgentSurfaceErrorCode::InvalidRequest,
                "Windows paths can only be used on a Windows host.",
            ),
            Self::ParentNotAbsolute => (
                AgentSurfaceErrorCode::InvalidRequest,
                "The parent folder must be an absolute path.",
            ),
            Self::ParentMissing => (
                AgentSurfaceErrorCode::NotFound,
                "The parent folder does not exist.",
            ),
            Self::ParentNotDirectory => (
                AgentSurfaceErrorCode::FailedPrecondition,
                "The parent is not a folder.",
            ),
            Self::AlreadyExists => (
                AgentSurfaceErrorCode::Conflict,
                "A file or folder with this name already exists.",
            ),
            Self::PermissionDenied => (
                AgentSurfaceErrorCode::PermissionDenied,
                "Permission denied creating the folder.",
            ),
            Self::ProtectedLocation => (
                AgentSurfaceErrorCode::PermissionDenied,
                "Folders cannot be created in this location.",
            ),
            Self::Failed => (
                AgentSurfaceErrorCode::Internal,
                "The folder could not be created.",
            ),
        };
        CommandError {
            code,
            reason: self.reason().to_owned(),
            message: message.to_owned(),
            retryable: false,
            details: None,
        }
    }
}

/// Makes the folder `name` under `parent_path` for Add project (resolved as `browse_directory`
/// resolves a path, absolute only). The parent must be an existing folder outside a Git folder and
/// outside the host's data folder `internal` (its managed worktrees excepted). The answer's `fullPath` is the
/// parent as resolved (not through its links) joined with `name`. Blocking.
pub fn create_browsed_directory(
    parent_path: &str,
    name: &str,
    internal: Option<&Path>,
) -> Result<DirectoryBrowseEntry, CreateDirectoryError> {
    create_browsed_directory_on(parent_path, name, internal, cfg!(windows))
}

pub(super) fn create_browsed_directory_on(
    parent_path: &str,
    name: &str,
    internal: Option<&Path>,
    windows: bool,
) -> Result<DirectoryBrowseEntry, CreateDirectoryError> {
    use crate::files::browse::{BrowseError, resolve_target};
    if !valid_folder_name_on(name, windows) {
        return Err(CreateDirectoryError::InvalidName);
    }
    let lexical = resolve_target(parent_path, None).map_err(|e| match e {
        BrowseError::WindowsPathUnsupported => CreateDirectoryError::WindowsPathUnsupported,
        _ => CreateDirectoryError::ParentNotAbsolute,
    })?;
    let real = fs::canonicalize(&lexical).map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => CreateDirectoryError::ParentMissing,
        io::ErrorKind::PermissionDenied => CreateDirectoryError::PermissionDenied,
        _ if e.raw_os_error() == Some(libc_enotdir()) => CreateDirectoryError::ParentNotDirectory,
        _ => CreateDirectoryError::Failed,
    })?;
    if !fs::metadata(&real)
        .map_err(|_| CreateDirectoryError::Failed)?
        .is_dir()
    {
        return Err(CreateDirectoryError::ParentNotDirectory);
    }
    let guard = InternalGuard::new(internal).map_err(|_| CreateDirectoryError::Failed)?;
    let target = real.join(name);
    if in_git_folder(&real)
        || in_git_folder(&lexical)
        || !matches!(
            guard.place_with_scope(&real, None),
            InternalPlace::Outside | InternalPlace::Worktree
        )
        || guard.is_blocked_resolved(&target)
    {
        return Err(CreateDirectoryError::ProtectedLocation);
    }
    let made = {
        #[cfg(unix)]
        {
            crate::files::anchored::open_root(&real)
                .and_then(|held| crate::files::anchored::mkdir_at(&held, OsStr::new(name)))
        }
        #[cfg(windows)]
        {
            pin::pin(&real).and_then(|held| {
                let made = fs::create_dir(&target);
                drop(held);
                made
            })
        }
        #[cfg(not(any(unix, windows)))]
        {
            fs::create_dir(&target)
        }
    };
    match made {
        Ok(()) => Ok(DirectoryBrowseEntry {
            name: name.to_owned(),
            full_path: lexical.join(name).to_string_lossy().into_owned(),
        }),
        Err(e) => Err(match e.kind() {
            io::ErrorKind::AlreadyExists => CreateDirectoryError::AlreadyExists,
            io::ErrorKind::PermissionDenied => CreateDirectoryError::PermissionDenied,
            io::ErrorKind::NotFound => CreateDirectoryError::ParentMissing,
            _ => CreateDirectoryError::Failed,
        }),
    }
}

/// Windows: a folder held open as itself while a name is made in it.
#[cfg(windows)]
mod pin {
    use std::fs::File;
    use std::io;
    use std::path::Path;

    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
    const FILE_SHARE_READ: u32 = 0x0001;
    const FILE_SHARE_WRITE: u32 = 0x0002;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFinalPathNameByHandleW(
            handle: *mut std::ffi::c_void,
            path: *mut u16,
            len: u32,
            flags: u32,
        ) -> u32;
    }

    /// The folder at the canonical `expected`, opened without following a reparse point and without
    /// delete sharing (it cannot be renamed, removed or replaced while held, nor can a folder above
    /// it); refused unless it is a plain folder whose final path is `expected`.
    pub(super) fn pin(expected: &Path) -> io::Result<File> {
        use std::os::windows::ffi::OsStringExt;
        use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
        use std::os::windows::io::AsRawHandle;
        let moved = || io::Error::other("the folder is not the one that was checked");
        let file = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
            .open(expected)?;
        let meta = file.metadata()?;
        if !meta.is_dir() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return Err(moved());
        }
        let handle = file.as_raw_handle();
        // SAFETY: a null buffer asks for the length; `file` holds the live handle.
        let needed = unsafe { GetFinalPathNameByHandleW(handle, std::ptr::null_mut(), 0, 0) };
        if needed == 0 || needed > 32768 {
            return Err(moved());
        }
        let mut buffer = vec![0u16; needed as usize];
        // SAFETY: `buffer` has `needed` writable UTF-16 units; the handle is live.
        let written = unsafe { GetFinalPathNameByHandleW(handle, buffer.as_mut_ptr(), needed, 0) };
        if written == 0 || written >= needed {
            return Err(moved());
        }
        let actual = std::ffi::OsString::from_wide(&buffer[..written as usize]);
        if fold(&actual.to_string_lossy()) != fold(&expected.to_string_lossy()) {
            return Err(moved());
        }
        Ok(file)
    }

    /// A Windows path compared case-insensitively, without its verbatim prefix or a trailing `\`.
    fn fold(path: &str) -> String {
        let plain = if let Some(rest) = path.strip_prefix(r"\\?\UNC\") {
            format!(r"\\{rest}")
        } else {
            path.strip_prefix(r"\\?\").unwrap_or(path).to_owned()
        };
        let mut folded = plain.replace('/', "\\").to_lowercase();
        while folded.len() > 3 && folded.ends_with('\\') {
            folded.pop();
        }
        folded
    }
}

#[cfg(test)]
#[path = "create_dir_tests.rs"]
mod tests;
