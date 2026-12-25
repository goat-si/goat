//! Read-only volume and macOS AppTranslocation guards for host updates (Part 9-02 §2.3).
//!
//! On modern macOS, `/` is the signed system volume (`MNT_RDONLY`) while `/Users`, `/tmp`, `/var`
//! and `/Applications` live on the writable Data volume. A walk that treats "cannot see this
//! directory" as "does not exist" climbs to `/` and refuses a writable prefix. This guard
//! absolutizes first, follows a symlink only when `symlink_metadata` says it is one, climbs only
//! on `ENOENT`/`ENOTDIR`, and fails closed on `EACCES` and other errors.

use std::{
    io,
    path::{Component, Path, PathBuf},
};

/// Refuses an update whose prefix is AppTranslocated or sits on a read-only mount.
pub fn ensure_update_prefix_writable(prefix: &Path) -> Result<(), String> {
    ensure_writable_with(prefix, &RealProbe)
}

fn ensure_writable_with(prefix: &Path, probe: &impl VolumeProbe) -> Result<(), String> {
    let absolute = std::path::absolute(prefix).map_err(|e| format!("update prefix: {e}"))?;
    let lexical = lexical_normalize(&absolute);
    if has_translocation(&lexical) {
        return Err(
            "update refused: the install prefix is on a macOS AppTranslocation volume".into(),
        );
    }
    let existing = resolve_existing(&lexical, probe)?;
    if has_translocation(&existing) {
        return Err(
            "update refused: the install prefix is on a macOS AppTranslocation volume".into(),
        );
    }
    match probe.is_readonly_mount(&existing) {
        Ok(false) => Ok(()),
        Ok(true) => Err(format!(
            "update refused: {} is on a read-only volume",
            prefix.display()
        )),
        Err(e) => Err(format!("update prefix volume: {e}")),
    }
}

fn has_translocation(path: &Path) -> bool {
    path.components().any(|component| {
        matches!(component, Component::Normal(name) if name.eq_ignore_ascii_case("AppTranslocation"))
    })
}

fn lexical_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push(component);
                }
            }
            other => out.push(other),
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EntryKind {
    Dir,
    File,
    Symlink,
    Other,
}

trait VolumeProbe {
    fn symlink_metadata(&self, path: &Path) -> io::Result<EntryKind>;
    fn read_link(&self, path: &Path) -> io::Result<PathBuf>;
    fn is_readonly_mount(&self, path: &Path) -> io::Result<bool>;
}

fn resolve_existing(start: &Path, probe: &impl VolumeProbe) -> Result<PathBuf, String> {
    let mut current = start.to_path_buf();
    for _ in 0..40 {
        match probe.symlink_metadata(&current) {
            Ok(EntryKind::Symlink) => {
                let target = probe
                    .read_link(&current)
                    .map_err(|e| format!("update prefix link: {e}"))?;
                let next = if target.is_absolute() {
                    lexical_normalize(&target)
                } else {
                    match current.parent() {
                        Some(parent) => lexical_normalize(&parent.join(target)),
                        None => lexical_normalize(&target),
                    }
                };
                if next == current {
                    return Err("update prefix symlink loop".into());
                }
                current = next;
            }
            Ok(EntryKind::Dir | EntryKind::File | EntryKind::Other) => return Ok(current),
            Err(e) if is_absent(&e) => match current.parent() {
                Some(parent) if parent != current => current = parent.to_path_buf(),
                _ => return Err("update prefix does not exist".into()),
            },
            Err(e) => return Err(format!("update prefix: {e}")),
        }
    }
    Err("update prefix has too many links".into())
}

fn is_absent(err: &io::Error) -> bool {
    if err.kind() == io::ErrorKind::NotFound || err.kind() == io::ErrorKind::NotADirectory {
        return true;
    }
    #[cfg(unix)]
    {
        matches!(err.raw_os_error(), Some(code) if code == libc::ENOENT || code == libc::ENOTDIR)
    }
    #[cfg(not(unix))]
    {
        false
    }
}

struct RealProbe;

impl VolumeProbe for RealProbe {
    fn symlink_metadata(&self, path: &Path) -> io::Result<EntryKind> {
        let meta = std::fs::symlink_metadata(path)?;
        let kind = meta.file_type();
        if kind.is_symlink() {
            Ok(EntryKind::Symlink)
        } else if kind.is_dir() {
            Ok(EntryKind::Dir)
        } else if kind.is_file() {
            Ok(EntryKind::File)
        } else {
            Ok(EntryKind::Other)
        }
    }

    fn read_link(&self, path: &Path) -> io::Result<PathBuf> {
        std::fs::read_link(path)
    }

    fn is_readonly_mount(&self, path: &Path) -> io::Result<bool> {
        mount_is_readonly(path)
    }
}

#[cfg(unix)]
fn mount_is_readonly(path: &Path) -> io::Result<bool> {
    use std::os::unix::ffi::OsStrExt;
    let mut bytes = path.as_os_str().as_bytes().to_vec();
    bytes.push(0);
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        let mut stat: libc::statfs = unsafe { std::mem::zeroed() };
        let rc = unsafe { libc::statfs(bytes.as_ptr().cast(), &mut stat) };
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(stat.f_flags & (libc::MNT_RDONLY as u32) != 0)
    }
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    {
        let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
        let rc = unsafe { libc::statvfs(bytes.as_ptr().cast(), &mut stat) };
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(stat.f_flag & libc::ST_RDONLY != 0)
    }
}

/// Asks the volume the folder is on, through links. The read-only attribute of a folder says nothing: Windows sets it on
/// ordinary folders and does not heed it.
#[cfg(windows)]
fn mount_is_readonly(path: &Path) -> io::Result<bool> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::{
        ERROR_INVALID_FUNCTION, ERROR_INVALID_PARAMETER, ERROR_NOT_SUPPORTED,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, GetVolumeInformationByHandleW,
    };
    const FILE_READ_ONLY_VOLUME: u32 = 0x0008_0000;
    let folder = std::fs::OpenOptions::new()
        .access_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?;
    let mut flags = 0;
    // SAFETY: the handle is open for the call and flags is writable. Every other answer is left out.
    let ok = unsafe {
        GetVolumeInformationByHandleW(
            folder.as_raw_handle(),
            null_mut(),
            0,
            null_mut(),
            null_mut(),
            &mut flags,
            null_mut(),
            0,
        )
    };
    if ok != 0 {
        return Ok(flags & FILE_READ_ONLY_VOLUME != 0);
    }
    let error = io::Error::last_os_error();
    let unknown = [
        ERROR_INVALID_FUNCTION,
        ERROR_INVALID_PARAMETER,
        ERROR_NOT_SUPPORTED,
    ];
    // A file system that does not know the question: the update's own writes tell.
    if (error.raw_os_error()).is_some_and(|code| unknown.iter().any(|known| *known as i32 == code))
    {
        return Ok(false);
    }
    Err(error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;

    #[derive(Clone)]
    enum Node {
        Dir { readonly: bool },
        Link(PathBuf),
        Error(io::ErrorKind),
    }

    struct FakeProbe {
        nodes: HashMap<PathBuf, Node>,
        readonly_queries: Mutex<Vec<PathBuf>>,
    }

    impl VolumeProbe for FakeProbe {
        fn symlink_metadata(&self, path: &Path) -> io::Result<EntryKind> {
            match self.nodes.get(path) {
                Some(Node::Dir { .. }) => Ok(EntryKind::Dir),
                Some(Node::Link(_)) => Ok(EntryKind::Symlink),
                Some(Node::Error(kind)) => Err(io::Error::new(*kind, "probe")),
                None => Err(io::Error::new(io::ErrorKind::NotFound, "missing")),
            }
        }

        fn read_link(&self, path: &Path) -> io::Result<PathBuf> {
            match self.nodes.get(path) {
                Some(Node::Link(target)) => Ok(target.clone()),
                _ => Err(io::Error::new(io::ErrorKind::InvalidInput, "not a link")),
            }
        }

        fn is_readonly_mount(&self, path: &Path) -> io::Result<bool> {
            self.readonly_queries
                .lock()
                .unwrap()
                .push(path.to_path_buf());
            match self.nodes.get(path) {
                Some(Node::Dir { readonly }) => Ok(*readonly),
                _ => Err(io::Error::new(io::ErrorKind::NotFound, "no mount")),
            }
        }
    }

    #[test]
    fn app_translocation_is_refused_before_any_mount_check() {
        let probe = FakeProbe {
            nodes: HashMap::new(),
            readonly_queries: Mutex::new(Vec::new()),
        };
        let err = ensure_writable_with(
            Path::new("/private/var/folders/x/AppTranslocation/ABC/d/GOAT.app"),
            &probe,
        )
        .unwrap_err();
        assert!(err.contains("AppTranslocation"), "{err}");
        assert!(probe.readonly_queries.lock().unwrap().is_empty());
    }

    /// path as this system writes it: on Windows it gets the current drive, as every prefix does before it is judged.
    fn at(path: &str) -> PathBuf {
        std::path::absolute(path).unwrap()
    }

    #[test]
    fn a_readonly_root_does_not_condemn_a_writable_data_volume() {
        let mut nodes = HashMap::new();
        nodes.insert(at("/"), Node::Dir { readonly: true });
        nodes.insert(at("/Users"), Node::Dir { readonly: false });
        let probe = FakeProbe {
            nodes,
            readonly_queries: Mutex::new(Vec::new()),
        };
        ensure_writable_with(Path::new("/Users/me/GOAT"), &probe).unwrap();
        let queries = probe.readonly_queries.lock().unwrap().clone();
        assert_eq!(queries, vec![at("/Users")]);
    }

    #[test]
    fn permission_errors_do_not_climb_to_root() {
        let mut nodes = HashMap::new();
        nodes.insert(at("/secret"), Node::Error(io::ErrorKind::PermissionDenied));
        nodes.insert(at("/"), Node::Dir { readonly: true });
        let probe = FakeProbe {
            nodes,
            readonly_queries: Mutex::new(Vec::new()),
        };
        let err = ensure_writable_with(Path::new("/secret/child"), &probe).unwrap_err();
        assert!(!err.contains("read-only"), "{err}");
        assert!(err.contains("probe"), "{err}");
        assert!(probe.readonly_queries.lock().unwrap().is_empty());
    }

    #[test]
    fn a_dangling_symlink_is_judged_on_its_target_volume() {
        let mut nodes = HashMap::new();
        nodes.insert(
            at("/Applications/GOAT.app"),
            Node::Link(at("/Volumes/RO/GOAT.app")),
        );
        nodes.insert(at("/Volumes/RO"), Node::Dir { readonly: true });
        nodes.insert(at("/"), Node::Dir { readonly: false });
        nodes.insert(at("/Applications"), Node::Dir { readonly: false });
        nodes.insert(at("/Volumes"), Node::Dir { readonly: false });
        let probe = FakeProbe {
            nodes,
            readonly_queries: Mutex::new(Vec::new()),
        };
        let err = ensure_writable_with(Path::new("/Applications/GOAT.app"), &probe).unwrap_err();
        assert!(err.contains("read-only"), "{err}");
    }

    #[test]
    fn the_real_temp_dir_is_writable() {
        let dir = tempfile::tempdir().unwrap();
        ensure_update_prefix_writable(dir.path()).unwrap();
    }

    /// Windows sets the read-only attribute on ordinary folders (Documents, Program Files), and it stops no write there.
    #[cfg(windows)]
    #[test]
    fn a_folder_with_the_read_only_attribute_is_not_a_read_only_volume() {
        let dir = tempfile::tempdir().unwrap();
        let mut permissions = std::fs::metadata(dir.path()).unwrap().permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(dir.path(), permissions).unwrap();
        std::fs::write(dir.path().join("file"), "").unwrap();
        ensure_update_prefix_writable(dir.path()).unwrap();
        // Nothing there yet: the nearest folder answers.
        ensure_update_prefix_writable(&dir.path().join("a/b")).unwrap();
    }
}
