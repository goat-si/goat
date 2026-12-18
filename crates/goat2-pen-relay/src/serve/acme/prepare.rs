//! prepareCache (pen/internal/cli/relaycmd.go:409-427): the --autocert cache holds the TLS private key, so it must
//! be a directory only its owner can use.
//!
//! Unix: os.MkdirAll(dir, 0o700), os.Stat, then pen/internal/state OwnerOnly (mode & 0o077 == 0,
//! private_unix.go:16-22) and, when that fails or says no, RestrictDir (chmod 0700, private_unix.go:7-10).
//!
//! Windows: Go replaces the directory's DACL with one protected ACE for the current user (private_windows.go). The
//! relay crate has no Windows security API among its dependencies, so it can neither check nor set that ACL:
//! prepare_cache creates the directory and checks that it is one, then refuses with the "cannot be made private"
//! message rather than keep a TLS key in a directory whose access it cannot vouch for.

use std::io;
use std::path::Path;

use crate::Error;

/// Makes dir a directory private to its owner, creating it (and its parents) with mode 0700, with Go's messages:
/// "mkdir <dir>: not a directory" when a file is in the way (os.MkdirAll's *PathError), "--cache <dir> is not a
/// directory", and "--cache <dir> is open to other users and cannot be made private: <err>".
pub fn prepare_cache(dir: &Path) -> Result<(), Error> {
    prepare_cache_with(dir, restrict_dir)
}

pub(crate) fn prepare_cache_with(
    dir: &Path,
    restrict: impl Fn(&Path) -> io::Result<()>,
) -> Result<(), Error> {
    mkdir_all(dir)?;
    let meta = std::fs::metadata(dir).map_err(|e| path_error("stat", dir, &e))?;
    if !meta.is_dir() {
        return Err(Error::Config(format!(
            "--cache {} is not a directory",
            dir.display()
        )));
    }
    if !owner_only(&meta) {
        restrict(dir).map_err(|e| {
            Error::Config(format!(
                "--cache {} is open to other users and cannot be made private: {}",
                dir.display(),
                go_error_text(&e)
            ))
        })?;
    }
    Ok(())
}

/// os.MkdirAll(dir, 0o700): nothing to do for an existing directory, ENOTDIR for an existing non-directory.
fn mkdir_all(dir: &Path) -> Result<(), Error> {
    match std::fs::metadata(dir) {
        Ok(meta) if meta.is_dir() => return Ok(()),
        Ok(_) => {
            return Err(Error::Io(io::Error::other(format!(
                "mkdir {}: not a directory",
                dir.display()
            ))));
        }
        Err(_) => {}
    }
    super::cache::create_private_dir_all(dir).map_err(Error::Io)
}

fn path_error(op: &str, dir: &Path, e: &io::Error) -> Error {
    Error::Io(io::Error::new(
        e.kind(),
        format!("{op} {}: {}", dir.display(), go_error_text(e)),
    ))
}

/// Go prints an errno as the C library's lowercase text ("permission denied"); Rust as "Permission denied (os error
/// 13)". Use Go's form for OS errors; other errors keep their text.
pub(crate) fn go_error_text(e: &io::Error) -> String {
    let text = e.to_string();
    let Some(code) = e.raw_os_error() else {
        return text;
    };
    let text = text
        .strip_suffix(&format!(" (os error {code})"))
        .unwrap_or(&text);
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_lowercase().chain(chars).collect(),
        None => String::new(),
    }
}

#[cfg(unix)]
fn owner_only(meta: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    meta.permissions().mode() & 0o077 == 0
}

#[cfg(unix)]
fn restrict_dir(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).map_err(|e| {
        io::Error::new(
            e.kind(),
            format!("chmod {}: {}", dir.display(), go_error_text(&e)),
        )
    })
}

#[cfg(not(unix))]
fn owner_only(_meta: &std::fs::Metadata) -> bool {
    false
}

#[cfg(not(unix))]
fn restrict_dir(_dir: &Path) -> io::Result<()> {
    Err(io::Error::other(
        "owner-only access lists are not supported by this build on this platform",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn p3d_prepare_cache_reports_a_directory_it_cannot_restrict() {
        use std::os::unix::fs::PermissionsExt as _;
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("acme");
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o750)).unwrap();
        let err = prepare_cache_with(&dir, |p| {
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("chmod {}: operation not permitted", p.display()),
            ))
        })
        .unwrap_err();
        assert_eq!(
            err.to_string(),
            format!(
                "--cache {d} is open to other users and cannot be made private: chmod {d}: operation not permitted",
                d = dir.display()
            )
        );
        // A private directory is never touched.
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        prepare_cache_with(&dir, |_| panic!("restricted a private directory")).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn p3d_prepare_cache_keeps_go_errno_text() {
        let e = io::Error::from_raw_os_error(1);
        assert_eq!(go_error_text(&e), "operation not permitted");
        assert_eq!(go_error_text(&io::Error::other("Plain")), "Plain");
    }
}
