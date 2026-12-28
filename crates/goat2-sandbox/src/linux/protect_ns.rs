//! Read-only repository control files on the Landlock path.
//!
//! Landlock can only add permissions, so it cannot take `.git/hooks` out of a writable worktree. Before
//! Landlock and seccomp apply, the launcher therefore enters a private mount namespace and mounts each
//! protected path over itself read-only ([crate::workspace_protect]). Folders above such a path are
//! mounted over themselves writable: a mount point cannot be renamed or removed. Afterwards seccomp
//! denies every mount call and CAP_SYS_ADMIN is gone, so the program cannot undo the mounts.

use std::ffi::{CStr, CString, OsStr};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use crate::error::SandboxError;
use crate::linux::bwrap::open_pinned_mount_fd;
use crate::policy::SandboxPolicy;
use crate::workspace_protect::{
    Placeholder, ProtectedState, SELF_COMMON_DIR, WorkspaceProtection, resolve_workspace_protection,
};

pub(crate) const STAGE: &str = "linux_workspace_protect";

const CAP_SYS_ADMIN: libc::c_ulong = 21;
const NO_NAMESPACE: &str = "the kernel or container blocks unprivileged user namespaces, which keep \
     .git/hooks, .git/config and agent settings read-only in a writable workspace; allow them for \
     goat2-sandbox-exec (on Ubuntu: an AppArmor profile with `userns,`, see \
     kernel.apparmor_restrict_unprivileged_userns)";

fn failed(detail: String) -> SandboxError {
    SandboxError::EnforcementFailed {
        stage: STAGE,
        detail,
    }
}

fn os_failed(what: &str, path: &Path) -> SandboxError {
    let err = io::Error::last_os_error();
    failed(format!("{what} {path:?}: {err}"))
}

/// Protect `policy`'s writable workspaces for this process and everything it starts. Does nothing when
/// only scratch folders are writable. Any refusal by the kernel is an error.
pub(crate) fn protect_workspaces(policy: &SandboxPolicy) -> Result<(), SandboxError> {
    if resolve_workspace_protection(policy)?.is_empty() {
        return Ok(());
    }
    let cwd = std::env::current_dir()
        .map_err(|err| failed(format!("cannot read the working directory: {err}")))?;
    enter_private_mount_namespace()?;
    // After the namespace, so a refused launch leaves no placeholder behind.
    let protection = create_placeholders(policy)?;
    for dir in &protection.pinned_dirs {
        mount_over_itself(dir, false, false)?;
    }
    for entry in &protection.read_only {
        match entry.state {
            ProtectedState::Present => mount_over_itself(&entry.path, false, true)?,
            ProtectedState::Link => mount_over_itself(&entry.path, true, true)?,
            // Nothing git reads, or a read-only file system.
            ProtectedState::Missing(_) => {}
            ProtectedState::DanglingTarget => return Err(dangling(&entry.path)),
        }
    }
    // The working directory still points below the new mounts.
    std::env::set_current_dir(&cwd)
        .map_err(|err| failed(format!("cannot re-enter {cwd:?}: {err}")))?;
    drop_mount_privilege()
}

fn dangling(path: &Path) -> SandboxError {
    failed(format!(
        "a protected path is a link to {path:?}, which does not exist; remove the link or create it"
    ))
}

fn enter_private_mount_namespace() -> Result<(), SandboxError> {
    // SAFETY: plain syscalls without pointers; the launcher has one thread.
    if unsafe { libc::unshare(libc::CLONE_NEWNS) } != 0 {
        enter_user_and_mount_namespace().map_err(no_namespace)?;
    }
    make_mounts_private().map_err(no_namespace)
}

fn no_namespace(refused: NamespaceRefused) -> SandboxError {
    failed(format!("{refused}: {NO_NAMESPACE}"))
}

/// The step on the way to private mounts that the kernel refused.
#[derive(Debug, thiserror::Error)]
#[error("{step} ({source})")]
pub(crate) struct NamespaceRefused {
    step: &'static str,
    pub(crate) source: io::Error,
}

impl NamespaceRefused {
    fn new(step: &'static str, source: io::Error) -> Self {
        Self { step, source }
    }
}

/// A new user namespace that maps this user to itself, and a mount namespace that belongs to it.
pub(crate) fn enter_user_and_mount_namespace() -> Result<(), NamespaceRefused> {
    enter_user_namespace_with(libc::CLONE_NEWNS)
}

/// A new user namespace that maps this user to itself, and the namespaces in "others", which belong to it.
pub(crate) fn enter_user_namespace_with(others: libc::c_int) -> Result<(), NamespaceRefused> {
    // SAFETY: infallible queries.
    let (uid, gid) = unsafe { (libc::geteuid(), libc::getegid()) };
    // SAFETY: a plain syscall without pointers; the launcher has one thread.
    if unsafe { libc::unshare(libc::CLONE_NEWUSER | others) } != 0 {
        let err = io::Error::last_os_error();
        return Err(NamespaceRefused::new("no user namespace", err));
    }
    for (file, text) in [
        ("/proc/self/setgroups", "deny".to_owned()),
        ("/proc/self/uid_map", format!("{uid} {uid} 1")),
        ("/proc/self/gid_map", format!("{gid} {gid} 1")),
    ] {
        std::fs::write(file, text).map_err(|err| NamespaceRefused::new(file, err))?;
    }
    Ok(())
}

/// Mounts made here from now on stay in this namespace.
pub(crate) fn make_mounts_private() -> Result<(), NamespaceRefused> {
    // SAFETY: constant NUL-terminated strings; the other pointers may be null for this call.
    let rc = unsafe {
        libc::mount(
            c"none".as_ptr(),
            c"/".as_ptr(),
            std::ptr::null(),
            libc::MS_REC | libc::MS_PRIVATE,
            std::ptr::null(),
        )
    };
    if rc != 0 {
        let err = io::Error::last_os_error();
        return Err(NamespaceRefused::new("private mounts", err));
    }
    Ok(())
}

/// The descriptor of `path` itself, opened without following a link anywhere on the way.
pub(crate) fn open_entry(path: &Path, is_link: bool) -> Result<OwnedFd, SandboxError> {
    let (parent, name) = parent_and_name(path)?;
    // SAFETY: `parent` is open and `name` is NUL-terminated.
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(os_failed("cannot open", path));
    }
    // SAFETY: a new descriptor this function owns.
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    // SAFETY: an all-zero `stat` is valid and the kernel fills it in.
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: `fd` is open and `stat` is writable.
    if unsafe { libc::fstat(fd.as_raw_fd(), &mut stat) } != 0 {
        return Err(os_failed("cannot inspect", path));
    }
    if ((stat.st_mode & libc::S_IFMT) == libc::S_IFLNK) != is_link {
        return Err(failed(format!("{path:?} changed while it was protected")));
    }
    Ok(fd)
}

fn parent_and_name(path: &Path) -> Result<(OwnedFd, CString), SandboxError> {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(failed(format!("{path:?} has no parent folder")));
    };
    let (fd, _) = open_pinned_mount_fd(parent)?;
    // SAFETY: `open_pinned_mount_fd` hands over a descriptor it opened.
    let parent = unsafe { OwnedFd::from_raw_fd(fd) };
    Ok((parent, c_name(name)?))
}

fn c_name(name: &OsStr) -> Result<CString, SandboxError> {
    CString::new(name.as_bytes()).map_err(|_| failed("a path contains a NUL byte".to_owned()))
}

/// Mount `path` over itself, read-only or only to hold its place.
pub(crate) fn mount_over_itself(
    path: &Path,
    is_link: bool,
    read_only: bool,
) -> Result<(), SandboxError> {
    let target = open_entry(path, is_link)?;
    let tree = copy_mount(&target, path)?;
    if read_only {
        make_read_only(&tree, true, path)?;
    }
    attach_mount(&tree, &target, path)?;
    if read_only {
        // Look again through the path, the way the program will.
        let seen = open_entry(path, is_link)?;
        // SAFETY: an all-zero `statvfs` is valid and the kernel fills it in.
        let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
        // SAFETY: `seen` is open and `stat` is writable.
        if unsafe { libc::fstatvfs(seen.as_raw_fd(), &mut stat) } != 0 {
            return Err(os_failed("cannot verify", path));
        }
        if stat.f_flag & libc::ST_RDONLY == 0 {
            return Err(failed(format!("{path:?} is still writable")));
        }
    }
    Ok(())
}

const EMPTY: &CStr = c"";

/// A detached copy of what is mounted at `source` and below. `source` must have been opened in this
/// mount namespace. `path` is only for messages, here and below.
pub(crate) fn copy_mount(source: &OwnedFd, path: &Path) -> Result<OwnedFd, SandboxError> {
    let tree_flags = libc::OPEN_TREE_CLONE as libc::c_long
        | libc::OPEN_TREE_CLOEXEC as libc::c_long
        | (libc::AT_EMPTY_PATH | libc::AT_RECURSIVE) as libc::c_long;
    // SAFETY: `source` is open and the path is an empty NUL-terminated string.
    let tree = unsafe {
        libc::syscall(
            libc::SYS_open_tree,
            source.as_raw_fd(),
            EMPTY.as_ptr(),
            tree_flags,
        )
    };
    if tree < 0 {
        return Err(os_failed("cannot copy the mount of", path));
    }
    // SAFETY: a new descriptor this function owns.
    Ok(unsafe { OwnedFd::from_raw_fd(tree as RawFd) })
}

/// Make the mount whose root is `mount` read-only, with every mount below it if `recursive`.
pub(crate) fn make_read_only(
    mount: &OwnedFd,
    recursive: bool,
    path: &Path,
) -> Result<(), SandboxError> {
    let attr = libc::mount_attr {
        attr_set: libc::MOUNT_ATTR_RDONLY,
        attr_clr: 0,
        propagation: 0,
        userns_fd: 0,
    };
    let depth = if recursive { libc::AT_RECURSIVE } else { 0 };
    // SAFETY: `mount` is open and `attr` is a complete `mount_attr` of the size given.
    let rc = unsafe {
        libc::syscall(
            libc::SYS_mount_setattr,
            mount.as_raw_fd(),
            EMPTY.as_ptr(),
            (libc::AT_EMPTY_PATH | depth) as libc::c_long,
            &attr as *const libc::mount_attr,
            std::mem::size_of::<libc::mount_attr>(),
        )
    };
    if rc != 0 {
        return Err(os_failed("cannot make read-only", path));
    }
    Ok(())
}

/// Put the detached mount `tree` over `target`.
pub(crate) fn attach_mount(
    tree: &OwnedFd,
    target: &OwnedFd,
    path: &Path,
) -> Result<(), SandboxError> {
    let move_flags =
        (libc::MOVE_MOUNT_F_EMPTY_PATH | libc::MOVE_MOUNT_T_EMPTY_PATH) as libc::c_long;
    // SAFETY: both descriptors are open and both paths are empty NUL-terminated strings.
    let rc = unsafe {
        libc::syscall(
            libc::SYS_move_mount,
            tree.as_raw_fd(),
            EMPTY.as_ptr(),
            target.as_raw_fd(),
            EMPTY.as_ptr(),
            move_flags,
        )
    };
    if rc != 0 {
        return Err(os_failed("cannot mount over", path));
    }
    Ok(())
}

/// Create what is missing at protected paths and resolve again. What still is missing afterwards is
/// on a read-only file system or needs no protection here.
pub(crate) fn create_placeholders(
    policy: &SandboxPolicy,
) -> Result<WorkspaceProtection, SandboxError> {
    let protection = resolve_workspace_protection(policy)?;
    let mut unwritable = Vec::new();
    for entry in &protection.read_only {
        match entry.state {
            ProtectedState::DanglingTarget => return Err(dangling(&entry.path)),
            ProtectedState::Missing(Some(placeholder)) => {
                let created = create_placeholder(&entry.path, placeholder)?;
                if !created {
                    unwritable.push(entry.path.clone());
                }
            }
            _ => {}
        }
    }
    let protection = resolve_workspace_protection(policy)?;
    for entry in &protection.read_only {
        if matches!(entry.state, ProtectedState::Missing(Some(_)))
            && !unwritable.contains(&entry.path)
        {
            return Err(failed(format!("{:?} was removed again", entry.path)));
        }
    }
    Ok(protection)
}

/// Whether the placeholder is there now. `false` on a read-only file system.
fn create_placeholder(path: &Path, placeholder: Placeholder) -> Result<bool, SandboxError> {
    // Only `.git/info`: a missing write path is an error, never something to create.
    if let Some(parent) = path.parent()
        && parent.file_name() == Some(OsStr::new("info"))
        && std::fs::symlink_metadata(parent).is_err_and(|err| err.kind() == io::ErrorKind::NotFound)
        && !create_placeholder(parent, Placeholder::EmptyDir)?
    {
        return Ok(false);
    }
    let (parent, name) = parent_and_name(path)?;
    let created = match placeholder {
        Placeholder::EmptyDir => {
            // SAFETY: `parent` is open and `name` is NUL-terminated.
            check(unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o755) })
        }
        Placeholder::EmptyFile => create_file(&parent, &name, b""),
        Placeholder::SelfCommonDir => create_common_dir_file(&parent, &name),
    };
    match created {
        Ok(()) => Ok(true),
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => Ok(true),
        Err(err) if err.kind() == io::ErrorKind::ReadOnlyFilesystem => Ok(false),
        Err(err) => Err(failed(format!("cannot create {path:?}: {err}"))),
    }
}

fn check(rc: libc::c_int) -> io::Result<()> {
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn create_file(parent: &OwnedFd, name: &CStr, content: &[u8]) -> io::Result<()> {
    use std::io::Write;
    // SAFETY: `parent` is open and `name` is NUL-terminated.
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0o644,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a new descriptor this function owns.
    let mut file = std::fs::File::from(unsafe { OwnedFd::from_raw_fd(fd) });
    file.write_all(content)
}

/// Appears complete or not at all: git fails on a `commondir` without content.
fn create_common_dir_file(parent: &OwnedFd, name: &CStr) -> io::Result<()> {
    // The final mount point persists across launches. Only the unpublished
    // staging file belongs to this call, even for siblings in the same process.
    let mut nonce = [0; 16];
    crate::egress_proxy::fill_random(&mut nonce)?;
    let temporary = CString::new(format!(
        ".goat2-commondir-{:032x}",
        u128::from_le_bytes(nonce)
    ))?;
    let dir = parent.as_raw_fd();
    create_file(parent, &temporary, SELF_COMMON_DIR)?;
    let moved = {
        // SAFETY: `dir` is open and both names are NUL-terminated.
        check(unsafe {
            libc::renameat2(
                dir,
                temporary.as_ptr(),
                dir,
                name.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        })
    };
    if moved.is_err() {
        // SAFETY: as above. Best effort: the name is this process's own.
        unsafe { libc::unlinkat(dir, temporary.as_ptr(), 0) };
    }
    moved
}

/// Give up CAP_SYS_ADMIN for good, including across exec as uid 0.
pub(crate) fn drop_mount_privilege() -> Result<(), SandboxError> {
    drop_capabilities(&[CAP_SYS_ADMIN])
}

/// Give up every capability for good, including across exec as uid 0.
pub(crate) fn drop_all_privileges() -> Result<(), SandboxError> {
    // The kernel answers EINVAL for the first number it does not know. Two sets of 32 fit in its interface.
    // SAFETY: prctl with integer arguments only.
    let known: Vec<libc::c_ulong> = (0..64)
        .take_while(|cap| unsafe { libc::prctl(libc::PR_CAPBSET_READ, *cap, 0, 0, 0) } >= 0)
        .collect();
    drop_capabilities(&known)
}

fn drop_capabilities(dropped: &[libc::c_ulong]) -> Result<(), SandboxError> {
    let zero: libc::c_ulong = 0;
    // SAFETY: prctl with integer arguments only.
    let rc = unsafe {
        libc::prctl(
            libc::PR_CAP_AMBIENT,
            libc::PR_CAP_AMBIENT_CLEAR_ALL as libc::c_ulong,
            zero,
            zero,
            zero,
        )
    };
    if rc != 0 {
        return Err(os_failed(
            "cannot clear ambient capabilities of",
            Path::new("self"),
        ));
    }
    for cap in dropped {
        // SAFETY: as above.
        if unsafe { libc::prctl(libc::PR_CAPBSET_DROP, *cap, zero, zero, zero) } != 0 {
            return Err(os_failed("cannot drop capabilities of", Path::new("self")));
        }
    }

    #[repr(C)]
    struct Header {
        version: u32,
        pid: libc::c_int,
    }
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Data {
        effective: u32,
        permitted: u32,
        inheritable: u32,
    }
    // _LINUX_CAPABILITY_VERSION_3: two sets of 32 capabilities.
    let mut header = Header {
        version: 0x2008_0522,
        pid: 0,
    };
    let mut data = [Data::default(); 2];
    // SAFETY: both structures have the layout version 3 defines and outlive the call.
    if unsafe { libc::syscall(libc::SYS_capget, &mut header, data.as_mut_ptr()) } != 0 {
        return Err(os_failed("cannot read capabilities of", Path::new("self")));
    }
    for cap in dropped {
        let kept = !(1u32 << (cap % 32));
        let set = &mut data[usize::from(*cap >= 32)];
        set.effective &= kept;
        set.permitted &= kept;
    }
    for set in &mut data {
        set.inheritable = 0;
    }
    // SAFETY: as above.
    if unsafe { libc::syscall(libc::SYS_capset, &mut header, data.as_ptr()) } != 0 {
        return Err(os_failed("cannot set capabilities of", Path::new("self")));
    }
    Ok(())
}

#[test]
fn concurrent_placeholder_publication_preserves_sibling_staging_files() {
    let dir = tempfile::tempdir().unwrap();
    let sibling = dir
        .path()
        .join(format!(".goat2-commondir-{}", std::process::id()));
    std::fs::write(&sibling, b"busy").unwrap();
    let parent: OwnedFd = std::fs::File::open(dir.path()).unwrap().into();
    let name = c"commondir";
    std::thread::scope(|scope| {
        let attempts: Vec<_> = (0..4)
            .map(|_| scope.spawn(|| create_common_dir_file(&parent, name)))
            .collect();
        let results: Vec<_> = attempts.into_iter().map(|a| a.join().unwrap()).collect();
        assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
        assert!(
            results
                .iter()
                .filter_map(|r| r.as_ref().err())
                .all(|e| e.kind() == io::ErrorKind::AlreadyExists)
        );
    });
    assert_eq!(std::fs::read(sibling).unwrap(), b"busy");
    assert_eq!(
        std::fs::read(dir.path().join("commondir")).unwrap(),
        SELF_COMMON_DIR
    );
}
