//! Evidence captured only at the ordinary thread worktree creation boundary.
use super::prepare::CreatedCheckout;
use goat2_contracts::ThreadId;
use std::path::{Path, PathBuf};

#[cfg(unix)]
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct Identity {
    pub path: PathBuf,
    pub device: u64,
    pub inode: u64,
    pub birth_seconds: u64,
    pub birth_nanos: u32,
}

#[cfg(unix)]
fn identity(path: &Path) -> std::io::Result<Identity> {
    use std::os::unix::fs::MetadataExt;
    let path = path.canonicalize()?;
    let metadata = std::fs::metadata(&path)?;
    let birth = metadata
        .created()?
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(std::io::Error::other)?;
    Ok(Identity {
        birth_seconds: birth.as_secs(),
        birth_nanos: birth.subsec_nanos(),
        path,
        device: metadata.dev(),
        inode: metadata.ino(),
    })
}

#[cfg(unix)]
fn git_dir(root: &Path) -> std::io::Result<PathBuf> {
    let dot = root.join(".git");
    if dot.is_dir() {
        return dot.canonicalize();
    }
    let text = std::fs::read_to_string(&dot)?;
    let name = text
        .trim()
        .strip_prefix("gitdir: ")
        .ok_or_else(|| std::io::Error::other("invalid gitdir"))?;
    root.join(name).canonicalize()
}

#[cfg(unix)]
fn common_dir(git: &Path) -> std::io::Result<PathBuf> {
    match std::fs::read_to_string(git.join("commondir")) {
        Ok(name) => git.join(name.trim()).canonicalize(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => git.canonicalize(),
        Err(e) => Err(e),
    }
}

/// Missing, malformed, unsupported, or changed evidence never proves ownership.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ownership {
    Confirmed,
    Unknown,
}

#[cfg(unix)]
fn receipt_path(data: &Path, id: &ThreadId) -> PathBuf {
    let name: String = id
        .as_str()
        .as_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    data.join("worktree-ownership").join(format!("{name}.json"))
}

#[cfg(unix)]
fn evidence(
    id: &ThreadId,
    project: &Path,
    checkout: &CreatedCheckout,
) -> std::io::Result<serde_json::Value> {
    let worktree = Path::new(&checkout.path).canonicalize()?;
    let registration = git_dir(&worktree)?;
    let common = common_dir(&registration)?;
    if common != common_dir(&git_dir(project)?)?
        || registration.parent() != Some(common.join("worktrees").as_path())
    {
        return Err(std::io::Error::other(
            "registration does not belong to project",
        ));
    }
    let backlink = std::fs::read_to_string(registration.join("gitdir"))?;
    if Path::new(backlink.trim()).canonicalize()? != worktree.join(".git").canonicalize()? {
        return Err(std::io::Error::other(
            "registration backlink does not match checkout",
        ));
    }
    Ok(
        serde_json::json!({"version": 2, "threadId": id.as_str(), "branch": checkout.branch,
        "repository": identity(&common)?, "registration": identity(&registration)?, "worktree": identity(&worktree)?}),
    )
}

/// The returned identity is the one compared with the saved evidence. A caller
/// must still revalidate it at the point of any destructive operation.
#[cfg(unix)]
pub fn confirmed_identity(
    data: &Path,
    id: &ThreadId,
    project: &Path,
    checkout: &CreatedCheckout,
) -> Option<Identity> {
    use std::io::Read;
    let dir = receipt_dir(data, false).ok()?;
    let name = receipt_path(data, id).file_name()?.to_owned();
    let file = open_child(&dir, &name, libc::O_RDONLY | libc::O_NONBLOCK, 0).ok()?;
    let meta = file.metadata().ok()?;
    use std::os::unix::fs::MetadataExt;
    if !meta.is_file()
        || meta.uid() != unsafe { libc::geteuid() }
        || meta.mode() & 0o077 != 0
        || meta.nlink() != 1
        || meta.len() > 16384
    {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(16385).read_to_end(&mut bytes).ok()?;
    if bytes.len() > 16384 {
        return None;
    }
    let saved: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let current = evidence(id, project, checkout).ok()?;
    if saved != current {
        return None;
    }
    serde_json::from_value(current.get("worktree")?.clone()).ok()
}

#[cfg(unix)]
pub fn check(data: &Path, id: &ThreadId, project: &Path, checkout: &CreatedCheckout) -> Ownership {
    if confirmed_identity(data, id, project, checkout).is_some() {
        Ownership::Confirmed
    } else {
        Ownership::Unknown
    }
}

#[cfg(not(unix))]
pub fn check(_: &Path, _: &ThreadId, _: &Path, _: &CreatedCheckout) -> Ownership {
    Ownership::Unknown
}

/// Failure to establish identity is Unknown: do not manufacture ownership evidence.
#[cfg(unix)]
pub fn record(
    data: &Path,
    id: &ThreadId,
    project: &Path,
    checkout: &CreatedCheckout,
) -> std::io::Result<()> {
    // Recording is best effort: launch must continue without cleanup authority.
    let _ = record_inner(data, id, project, checkout);
    Ok(())
}

#[cfg(not(unix))]
pub fn record(_: &Path, _: &ThreadId, _: &Path, _: &CreatedCheckout) -> std::io::Result<()> {
    Ok(())
}

#[cfg(unix)]
fn open_child(
    dir: &std::fs::File,
    name: &std::ffi::OsStr,
    flags: i32,
    mode: u32,
) -> std::io::Result<std::fs::File> {
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;
    let name = std::ffi::CString::new(name.as_bytes()).map_err(std::io::Error::other)?;
    // SAFETY: dir and the NUL-terminated name remain valid during openat.
    let fd = unsafe {
        libc::openat(
            dir.as_raw_fd(),
            name.as_ptr(),
            flags | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            mode as libc::c_uint,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: openat returned a new owned descriptor.
    Ok(unsafe { std::fs::File::from_raw_fd(fd) })
}

#[cfg(unix)]
fn receipt_dir(data: &Path, create: bool) -> std::io::Result<std::fs::File> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::MetadataExt;
    use std::path::Component;
    if !data.is_absolute() {
        return Err(std::io::Error::other("data path must be absolute"));
    }
    let mut dir = std::fs::File::open("/")?;
    for component in data.components() {
        let name = match component {
            Component::RootDir => continue,
            Component::Normal(n) => n,
            _ => return Err(std::io::Error::other("invalid data path")),
        };
        dir = open_child(&dir, name, libc::O_RDONLY | libc::O_DIRECTORY, 0)?;
        let m = dir.metadata()?;
        let uid = unsafe { libc::geteuid() };
        if (m.uid() != 0 && m.uid() != uid)
            || (m.mode() & 0o022 != 0 && !(m.uid() == 0 && m.mode() & (libc::S_ISVTX as u32) != 0))
        {
            return Err(std::io::Error::other("untrusted data ancestor"));
        }
    }
    let m = dir.metadata()?;
    if m.uid() != unsafe { libc::geteuid() } {
        return Err(std::io::Error::other("untrusted data directory"));
    }
    let name = std::ffi::OsStr::new("worktree-ownership");
    if create {
        let c = c"worktree-ownership";
        // SAFETY: dir is open, and c is a valid static C string.
        if unsafe { libc::mkdirat(dir.as_raw_fd(), c.as_ptr(), 0o700) } != 0 {
            let e = std::io::Error::last_os_error();
            if e.kind() != std::io::ErrorKind::AlreadyExists {
                return Err(e);
            }
        }
    }
    let child = open_child(&dir, name, libc::O_RDONLY | libc::O_DIRECTORY, 0)?;
    let m = child.metadata()?;
    if m.uid() != unsafe { libc::geteuid() } || m.mode() & 0o077 != 0 {
        return Err(std::io::Error::other("untrusted receipt directory"));
    }
    Ok(child)
}

#[cfg(unix)]
fn record_inner(
    data: &Path,
    id: &ThreadId,
    project: &Path,
    checkout: &CreatedCheckout,
) -> std::io::Result<()> {
    use std::io::Write;
    let value = evidence(id, project, checkout)?;
    let data_path = data.canonicalize()?;
    let project_path = project.canonicalize()?;
    let worktree_path = Path::new(&checkout.path).canonicalize()?;
    let repository_path = git_dir(&project_path).and_then(|git| common_dir(&git))?;
    if data_path.starts_with(&project_path)
        || data_path.starts_with(&worktree_path)
        || data_path.starts_with(&repository_path)
    {
        return Err(std::io::Error::other(
            "receipt store is inside a checkout or Git directory",
        ));
    }
    let bytes = serde_json::to_vec(&value)?;
    if bytes.len() > 16384 {
        return Err(std::io::Error::other("receipt too large"));
    }
    let dir = receipt_dir(data, true)?;
    let path = receipt_path(data, id);
    let mut file = match open_child(
        &dir,
        path.file_name()
            .ok_or_else(|| std::io::Error::other("invalid receipt name"))?,
        libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL,
        0o600,
    ) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return Ok(()),
        Err(e) => return Err(e),
    };
    file.write_all(&bytes)?;
    file.sync_all()?;
    dir.sync_all()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn receipt_requires_private_store_and_original_registration() {
        let scratch = tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let scratch_path = scratch.path().canonicalize().unwrap();
        let data = scratch_path.join("data");
        let project = scratch_path.join("project");
        let common = project.join(".git");
        let registration = common.join("worktrees/wt");
        let worktree = scratch_path.join("checkout");
        std::fs::create_dir(&data).unwrap();
        std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::create_dir_all(&registration).unwrap();
        std::fs::create_dir(&worktree).unwrap();
        std::fs::write(
            worktree.join(".git"),
            format!("gitdir: {}\n", registration.display()),
        )
        .unwrap();
        std::fs::write(registration.join("commondir"), "../..\n").unwrap();
        std::fs::write(
            registration.join("gitdir"),
            worktree.join(".git").to_string_lossy().as_bytes(),
        )
        .unwrap();
        let id = ThreadId::new("receipt-test");
        let checkout = CreatedCheckout {
            path: worktree.to_string_lossy().into_owned(),
            branch: "branch".into(),
        };
        record_inner(&data, &id, &project, &checkout).unwrap();
        assert_eq!(check(&data, &id, &project, &checkout), Ownership::Confirmed);
        let receipt = receipt_path(&data, &id);
        let original = std::fs::read(&receipt).unwrap();
        let mut legacy: serde_json::Value = serde_json::from_slice(&original).unwrap();
        legacy["version"] = 1.into();
        std::fs::write(&receipt, serde_json::to_vec(&legacy).unwrap()).unwrap();
        assert_eq!(check(&data, &id, &project, &checkout), Ownership::Unknown);
        std::fs::write(&receipt, &original).unwrap();
        std::fs::write(
            registration.join("gitdir"),
            project.join(".git").to_string_lossy().as_bytes(),
        )
        .unwrap();
        assert_eq!(check(&data, &id, &project, &checkout), Ownership::Unknown);
        std::fs::write(
            registration.join("gitdir"),
            worktree.join(".git").to_string_lossy().as_bytes(),
        )
        .unwrap();
        let old = common.join("worktrees/old");
        std::fs::rename(&registration, &old).unwrap();
        std::fs::create_dir(&registration).unwrap();
        std::fs::write(registration.join("commondir"), "../..\n").unwrap();
        std::fs::write(
            registration.join("gitdir"),
            worktree.join(".git").to_string_lossy().as_bytes(),
        )
        .unwrap();
        assert_eq!(check(&data, &id, &project, &checkout), Ownership::Unknown);
        std::fs::rename(&registration, common.join("worktrees/replacement")).unwrap();
        std::fs::rename(&old, &registration).unwrap();
        let linked = scratch_path.join("linked");
        symlink(&data, &linked).unwrap();
        assert_eq!(check(&linked, &id, &project, &checkout), Ownership::Unknown);
        std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert_eq!(check(&data, &id, &project, &checkout), Ownership::Unknown);
    }
}
