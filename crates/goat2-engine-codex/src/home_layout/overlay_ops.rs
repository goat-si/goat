//! Platform filesystem operations and link-state detection for `HomeLayout::AuthOverlay`.

use std::io;
use std::path::{Path, PathBuf};

use super::HomeLayoutError;
#[cfg(windows)]
use goat2_engine_api::private_fs;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum LinkState {
    Missing,
    Symlink {
        target: PathBuf,
        #[cfg_attr(not(windows), allow(dead_code))]
        is_dir: bool,
    },
    #[cfg_attr(not(windows), allow(dead_code))]
    Junction(PathBuf),
    #[cfg_attr(not(windows), allow(dead_code))]
    OtherReparsePoint,
    PlainDir,
    PlainFile,
    Other,
}

pub(super) trait OverlayOps {
    fn allow_fallback(&self) -> bool;
    fn case_insensitive(&self) -> bool;
    fn create_dir_link(&self, target: &Path, link: &Path) -> io::Result<()>;
    fn create_file_symlink(&self, target: &Path, link: &Path) -> io::Result<()>;
    fn create_hard_link(&self, target: &Path, link: &Path) -> io::Result<()>;
    fn link_state(&self, path: &Path) -> Result<LinkState, HomeLayoutError>;
    fn remove_link(&self, link: &Path, state: &LinkState) -> io::Result<()>;
    fn paths_match(&self, a: &Path, b: &Path) -> bool;
    /// Whether a symbolic link opens as what its target now is. Windows makes a link for a folder or
    /// for a file, and one of the wrong kind does not open.
    fn opens_as(&self, _state: &LinkState, _folder: bool) -> bool {
        true
    }
}

/// Strategy used when running [super::materialize_overlay_simulated] to simulate Windows privilege
/// or cross-volume fallback behavior on any OS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FallbackMode {
    /// File symlinks fail with `PermissionDenied`; directory links and NTFS-like hard links work.
    NoSymlinksHardLink,
    /// File symlinks fail with `PermissionDenied` and hard links fail with `CrossesDevices`,
    /// exercising atomic private copy-with-sync and manifest tracking.
    NoSymlinksCopyOnly,
}

pub(super) fn fs_error(
    operation: &'static str,
    path: &Path,
    target: Option<&Path>,
) -> impl FnOnce(io::Error) -> HomeLayoutError {
    let path = path.to_path_buf();
    let target = target.map(Path::to_path_buf);
    move |source| HomeLayoutError::FileSystem {
        operation,
        path,
        target,
        source,
    }
}

pub(super) fn paths_equal_platform(a: &Path, b: &Path) -> bool {
    #[cfg(windows)]
    {
        windows_paths_match(a, b)
    }
    #[cfg(not(windows))]
    {
        a == b
    }
}

#[cfg(any(windows, test))]
pub(super) fn windows_paths_match(a: &Path, b: &Path) -> bool {
    let normalize = |p: &Path| {
        let raw = p.to_string_lossy();
        let plain =
            goat2_engine_api::verbatim::simplify_verbatim(&raw).unwrap_or_else(|| raw.into_owned());
        let slash = plain.replace('/', "\\");
        trim_windows_trailing_backslashes(&slash).to_owned()
    };
    normalize(a).eq_ignore_ascii_case(&normalize(b))
}

#[cfg(any(windows, test))]
fn trim_windows_trailing_backslashes(s: &str) -> &str {
    // Preserve drive roots such as `C:\`, while trimming trailing slashes on subdirectories.
    let bytes = s.as_bytes();
    if bytes.len() == 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\' {
        return s;
    }
    let trimmed = s.trim_end_matches('\\');
    let tb = trimmed.as_bytes();
    if tb.len() == 2 && tb[0].is_ascii_alphabetic() && tb[1] == b':' && s.len() > 2 {
        &s[..3]
    } else if trimmed.is_empty() {
        s
    } else {
        trimmed
    }
}

pub(super) fn is_symlink_fallback_error(err: &io::Error) -> bool {
    let kind_match = matches!(
        err.kind(),
        io::ErrorKind::PermissionDenied | io::ErrorKind::Unsupported
    );
    let os_match = cfg!(windows) && matches!(err.raw_os_error(), Some(1 | 5 | 50 | 1314));
    kind_match || os_match
}

pub(super) fn is_hard_link_fallback_error(err: &io::Error) -> bool {
    let kind_match = matches!(
        err.kind(),
        io::ErrorKind::CrossesDevices
            | io::ErrorKind::Unsupported
            | io::ErrorKind::PermissionDenied
    );
    let os_match = cfg!(windows) && matches!(err.raw_os_error(), Some(1 | 5 | 17 | 50 | 1142));
    kind_match || os_match
}

/// Windows allows neither a symbolic link (ERROR_PRIVILEGE_NOT_HELD) nor a junction, or the drive's
/// format has no links (ERROR_INVALID_FUNCTION, ERROR_NOT_SUPPORTED).
pub(super) fn is_link_refused_error(err: &io::Error) -> bool {
    cfg!(windows) && matches!(err.raw_os_error(), Some(1 | 50 | 1314))
}

/// Another program has the file open or mapped (ERROR_ACCESS_DENIED while it is being deleted or
/// mapped, ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION, ERROR_USER_MAPPED_FILE).
pub(super) fn is_in_use_error(err: &io::Error) -> bool {
    cfg!(windows) && matches!(err.raw_os_error(), Some(5 | 32 | 33 | 1224))
}

pub(super) fn is_directory_symlink_meta(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileTypeExt as _;
        meta.file_type().is_symlink_dir()
    }
    #[cfg(not(windows))]
    {
        let _ = meta;
        false
    }
}

#[cfg(unix)]
pub(super) struct UnixOps;

#[cfg(unix)]
impl OverlayOps for UnixOps {
    fn allow_fallback(&self) -> bool {
        false
    }

    fn case_insensitive(&self) -> bool {
        false
    }

    fn create_dir_link(&self, target: &Path, link: &Path) -> io::Result<()> {
        std::os::unix::fs::symlink(target, link)
    }

    fn create_file_symlink(&self, target: &Path, link: &Path) -> io::Result<()> {
        std::os::unix::fs::symlink(target, link)
    }

    fn create_hard_link(&self, target: &Path, link: &Path) -> io::Result<()> {
        std::fs::hard_link(target, link)
    }

    fn link_state(&self, path: &Path) -> Result<LinkState, HomeLayoutError> {
        unix_link_state(path)
    }

    fn remove_link(&self, link: &Path, _state: &LinkState) -> io::Result<()> {
        std::fs::remove_file(link)
    }

    fn paths_match(&self, a: &Path, b: &Path) -> bool {
        a == b
    }
}

#[cfg(unix)]
pub(super) fn unix_link_state(path: &Path) -> Result<LinkState, HomeLayoutError> {
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(LinkState::Missing),
        Err(source) => Err(fs_error("readLink", path, None)(source)),
        Ok(m) if m.file_type().is_symlink() => std::fs::read_link(path)
            .map(|target| LinkState::Symlink {
                target,
                is_dir: false,
            })
            .map_err(fs_error("readLink", path, None)),
        Ok(m) if m.is_dir() => Ok(LinkState::PlainDir),
        Ok(m) if m.is_file() => Ok(LinkState::PlainFile),
        Ok(_) => Ok(LinkState::Other),
    }
}

#[cfg(windows)]
pub(super) struct WindowsOps;

#[cfg(windows)]
impl OverlayOps for WindowsOps {
    fn allow_fallback(&self) -> bool {
        true
    }

    fn case_insensitive(&self) -> bool {
        true
    }

    fn create_dir_link(&self, target: &Path, link: &Path) -> io::Result<()> {
        match std::os::windows::fs::symlink_dir(target, link) {
            Err(refused) if is_symlink_fallback_error(&refused) => {
                create_junction(target, link, refused)
            }
            made => made,
        }
    }

    fn create_file_symlink(&self, target: &Path, link: &Path) -> io::Result<()> {
        std::os::windows::fs::symlink_file(target, link)
    }

    fn create_hard_link(&self, target: &Path, link: &Path) -> io::Result<()> {
        std::fs::hard_link(target, link)
    }

    fn link_state(&self, path: &Path) -> Result<LinkState, HomeLayoutError> {
        windows_link_state(path)
    }

    fn remove_link(&self, link: &Path, state: &LinkState) -> io::Result<()> {
        match state {
            LinkState::Junction(_) => goat2_engine_api::windows_junction::remove(link),
            LinkState::Symlink { is_dir: true, .. } => {
                std::fs::remove_dir(link).or_else(|_| std::fs::remove_file(link))
            }
            _ => std::fs::remove_file(link).or_else(|_| std::fs::remove_dir(link)),
        }
    }

    fn paths_match(&self, a: &Path, b: &Path) -> bool {
        windows_paths_match(a, b)
    }

    fn opens_as(&self, state: &LinkState, folder: bool) -> bool {
        !matches!(state, LinkState::Symlink { is_dir, .. } if *is_dir != folder)
    }
}

/// A junction needs no privilege, but it opens only when its target is on a local drive. One to a
/// network folder is not made, and one that leads nowhere is taken back. Where a junction cannot
/// help, the answer is why the symbolic link was `refused`.
#[cfg(windows)]
pub(super) fn create_junction(target: &Path, link: &Path, refused: io::Error) -> io::Result<()> {
    let plain = goat2_engine_api::verbatim::plain_path(target);
    match goat2_engine_api::windows_junction::point(link, plain.as_ref()) {
        Ok(()) => {}
        // The system's own reason (no access, disk full) says more than the missing privilege.
        Err(err) if err.raw_os_error().is_some() && !is_link_refused_error(&err) => {
            return Err(err);
        }
        Err(_) => return Err(refused),
    }
    if target.is_dir() && !link.is_dir() {
        goat2_engine_api::windows_junction::remove(link)?;
        return Err(refused);
    }
    Ok(())
}

#[cfg(windows)]
pub(super) fn windows_link_state(path: &Path) -> Result<LinkState, HomeLayoutError> {
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(LinkState::Missing),
        Err(source) => Err(fs_error("readLink", path, None)(source)),
        Ok(m) if private_fs::is_link_or_reparse_point(&m) => {
            if let Ok(Some(dest)) = goat2_engine_api::windows_junction::read(path) {
                return Ok(LinkState::Junction(dest));
            }
            if m.file_type().is_symlink() {
                return std::fs::read_link(path)
                    .map(|target| LinkState::Symlink {
                        target,
                        is_dir: is_directory_symlink_meta(&m),
                    })
                    .map_err(fs_error("readLink", path, None));
            }
            Ok(LinkState::OtherReparsePoint)
        }
        Ok(m) if m.is_dir() => Ok(LinkState::PlainDir),
        Ok(m) if m.is_file() => Ok(LinkState::PlainFile),
        Ok(_) => Ok(LinkState::Other),
    }
}

pub(super) struct SimulatedFallbackOps {
    pub(super) mode: FallbackMode,
}

impl OverlayOps for SimulatedFallbackOps {
    fn allow_fallback(&self) -> bool {
        true
    }

    fn case_insensitive(&self) -> bool {
        true
    }

    fn create_dir_link(&self, target: &Path, link: &Path) -> io::Result<()> {
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(target, link)
        }
        #[cfg(windows)]
        {
            create_junction(target, link, io::Error::from_raw_os_error(1314))
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (target, link);
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "unsupported platform",
            ))
        }
    }

    fn create_file_symlink(&self, _target: &Path, _link: &Path) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "simulated Windows ERROR_PRIVILEGE_NOT_HELD",
        ))
    }

    fn create_hard_link(&self, target: &Path, link: &Path) -> io::Result<()> {
        match self.mode {
            FallbackMode::NoSymlinksHardLink => std::fs::hard_link(target, link),
            FallbackMode::NoSymlinksCopyOnly => Err(io::Error::new(
                io::ErrorKind::CrossesDevices,
                "simulated Windows ERROR_NOT_SAME_DEVICE",
            )),
        }
    }

    fn link_state(&self, path: &Path) -> Result<LinkState, HomeLayoutError> {
        #[cfg(unix)]
        {
            unix_link_state(path)
        }
        #[cfg(windows)]
        {
            windows_link_state(path)
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = path;
            Err(HomeLayoutError::Unsupported)
        }
    }

    fn remove_link(&self, link: &Path, state: &LinkState) -> io::Result<()> {
        #[cfg(unix)]
        {
            let _ = state;
            std::fs::remove_file(link)
        }
        #[cfg(windows)]
        {
            WindowsOps.remove_link(link, state)
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (link, state);
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "unsupported platform",
            ))
        }
    }

    fn paths_match(&self, a: &Path, b: &Path) -> bool {
        paths_equal_platform(a, b)
    }

    #[cfg(windows)]
    fn opens_as(&self, state: &LinkState, folder: bool) -> bool {
        WindowsOps.opens_as(state, folder)
    }
}
