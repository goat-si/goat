//! Putting the launcher process behind the Vault fence.

use std::collections::BTreeMap;
use std::ffi::{CStr, CString, OsStr};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use super::{build_vault_fence_seccomp, mounts};
use crate::error::SandboxError;
use crate::linux::{
    LANDLOCK_ACCESS_NET_CONNECT_TCP, LANDLOCK_SCOPE_ABSTRACT_UNIX_SOCKET, SeccompArch, protect_ns,
};
use crate::vault_fence::{
    FenceMount, FencePlan, FenceRefusal, FenceUnavailable, HiddenKind, VaultFencePolicy,
};

/// The first Landlock version with TCP port rules (Linux 6.7).
const MIN_FENCE_LANDLOCK_ABI: i64 = 4;
/// The first with a scope for abstract Unix sockets (Linux 6.12).
const ABSTRACT_SOCKET_LANDLOCK_ABI: i64 = 6;

/// Put this process and everything it starts behind the fence of `policy`. `program` is what the launcher
/// will start. A refusal can leave some layers in place, so the caller must then exit.
///
/// The process must have one thread, and no open descriptor may lead into a data folder.
pub fn enter_vault_fence(
    policy: &VaultFencePolicy,
    program: Option<&OsStr>,
) -> Result<(), FenceRefusal> {
    let mut plan = policy.plan()?;
    plan.require_protected(std::env::current_exe())?;
    let mut layers = KernelLayers::prepare(&plan.denied_loopback_ports)?;
    let cwd = std::env::current_dir()
        .map_err(|err| FenceRefusal::unsupported(format!("the working folder: {err}")))?;

    let needed: Vec<PathBuf> = std::iter::once(cwd.clone())
        .chain((policy.workspaces.iter()).filter_map(|dir| std::fs::canonicalize(dir).ok()))
        .collect();

    enter_namespaces()?;
    mounts::cover_second_names(&mut plan, &needed)?;
    mount(&plan).map_err(|err| FenceRefusal::unsupported(err.to_string()))?;
    // The old working folder still leads below the covers, so staying in it is not an option.
    std::env::set_current_dir(&cwd).map_err(|err| {
        FenceRefusal::unsupported(format!(
            "the working folder {cwd:?} is not visible behind the fence: {err}"
        ))
    })?;
    verify(&plan)?;
    if let Some(program) = program
        && !can_start(program, std::env::var_os("PATH").as_deref())
    {
        return Err(FenceRefusal::unsupported(format!(
            "the program {program:?} cannot be found behind the fence"
        )));
    }

    let step = |what: &str, err: io::Error| FenceRefusal::unsupported(format!("{what}: {err}"));
    layers
        .restrict_processes_and_ports()
        .map_err(|err| step("Landlock", err))?;
    protect_ns::drop_all_privileges().map_err(|err| FenceRefusal::unsupported(err.to_string()))?;
    no_new_privileges().map_err(|err| step("no_new_privs", err))?;
    layers
        .install_filter()
        .map_err(|err| step("seccomp", err))?;
    Ok(())
}

/// Keep other processes of this user from reading or tracing the launcher. Starting the program ends this.
pub fn hide_launcher_from_other_processes() -> io::Result<()> {
    set_dumpable(false)
}

fn set_dumpable(dumpable: bool) -> io::Result<()> {
    // SAFETY: prctl with integer arguments only.
    check(unsafe {
        libc::prctl(
            libc::PR_SET_DUMPABLE,
            libc::c_ulong::from(dumpable),
            0,
            0,
            0,
        )
    })
}

fn check(rc: libc::c_int) -> io::Result<()> {
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn no_new_privileges() -> io::Result<()> {
    // SAFETY: prctl with integer arguments only.
    check(unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) })
}

/// Always a user namespace, also for uid 0: a root launcher must not keep its capabilities on this machine.
fn enter_namespaces() -> Result<(), FenceRefusal> {
    let dumpable = |on| {
        set_dumpable(on).map_err(|err| FenceRefusal::unsupported(format!("PR_SET_DUMPABLE: {err}")))
    };
    // The files in /proc/self that hold the id maps belong to root while the process is not dumpable.
    dumpable(true)?;
    let entered = protect_ns::enter_user_and_mount_namespace()
        .and_then(|()| protect_ns::make_mounts_private());
    dumpable(false)?;
    entered.map_err(|refused| {
        FenceRefusal::new(namespace_refusal(&refused.source), refused.to_string())
    })
}

fn namespace_refusal(err: &io::Error) -> FenceUnavailable {
    let turned_off = ["max_user_namespaces", "max_mnt_namespaces"]
        .iter()
        .any(|limit| {
            std::fs::read_to_string(format!("/proc/sys/user/{limit}"))
                .is_ok_and(|text| text.trim() == "0")
        });
    namespace_refusal_for(err, turned_off)
}

/// Whether the machine refuses namespaces, or only this one now. A program can use up the user's namespaces or
/// processes, and that must not let the next agent start without the fence.
pub(super) fn namespace_refusal_for(err: &io::Error, turned_off: bool) -> FenceUnavailable {
    match err.raw_os_error() {
        Some(libc::EPERM | libc::EACCES | libc::EINVAL | libc::ENOSYS) => {
            FenceUnavailable::UserNamespaceBlocked
        }
        Some(libc::ENOSPC) if turned_off => FenceUnavailable::UserNamespaceBlocked,
        _ => FenceUnavailable::Unsupported,
    }
}

fn mount(plan: &FencePlan) -> Result<(), SandboxError> {
    // Copies of the visible folders, taken in the new namespace (the kernel copies only its own mounts) and
    // before anything is covered.
    let mut originals: BTreeMap<&Path, OwnedFd> = BTreeMap::new();
    for step in &plan.mounts {
        if let FenceMount::Show {
            path, read_only, ..
        } = step
        {
            let copy = protect_ns::copy_mount(&protect_ns::open_entry(path, false)?, path)?;
            if *read_only {
                protect_ns::make_read_only(&copy, true, path)?;
            }
            originals.insert(path, copy);
        }
    }

    let mut covers: Vec<&Path> = Vec::new();
    for step in &plan.mounts {
        match step {
            FenceMount::Cover { path } => {
                cover_folder(plan, path)?;
                covers.push(path);
            }
            FenceMount::Pin { path, link } => protect_ns::mount_over_itself(path, *link, false)?,
            FenceMount::Protect { path } => protect_ns::mount_over_itself(path, false, true)?,
            FenceMount::Show { path, create, .. } => {
                if *create {
                    std::fs::create_dir_all(path).map_err(|err| failed("make", path, &err))?;
                }
                let copy = originals.remove(path.as_path()).ok_or_else(|| {
                    failed("show", path, &io::Error::from(io::ErrorKind::NotFound))
                })?;
                protect_ns::attach_mount(&copy, &protect_ns::open_entry(path, false)?, path)?;
            }
            FenceMount::Link { path, target } => {
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent).map_err(|err| failed("make", parent, &err))?;
                }
                std::os::unix::fs::symlink(target, path)
                    .map_err(|err| failed("link", path, &err))?;
            }
            FenceMount::Hide {
                path,
                kind: HiddenKind::Folder,
            } => {
                cover_folder(plan, path)?;
                covers.push(path);
            }
            FenceMount::Hide { path, kind } => {
                // Reads as empty, and connecting to it is refused. Over a link this takes the place of the
                // link, so nothing follows it any more.
                let empty = Path::new("/dev/null");
                let copy = protect_ns::copy_mount(&protect_ns::open_entry(empty, false)?, empty)?;
                let target = open_planned(plan, path, *kind == HiddenKind::Link)?;
                protect_ns::attach_mount(&copy, &target, path)?;
            }
        }
    }
    for path in covers {
        // Only the cover itself: folders shown in it keep their own setting.
        protect_ns::make_read_only(&protect_ns::open_entry(path, false)?, false, path)?;
    }
    Ok(())
}

fn failed(what: &str, path: &Path, err: &io::Error) -> SandboxError {
    SandboxError::EnforcementFailed {
        stage: "linux_vault_fence",
        detail: format!("cannot {what} {path:?}: {err}"),
    }
}

fn cover_folder(plan: &FencePlan, path: &Path) -> Result<(), SandboxError> {
    let cover = new_tmpfs().map_err(|err| failed("cover", path, &err))?;
    protect_ns::attach_mount(&cover, &open_planned(plan, path, false)?, path)
}

/// Open what is about to be hidden, and make sure it is still what the plan found there. Otherwise the
/// original would stay visible under the name it was moved to.
fn open_planned(plan: &FencePlan, path: &Path, is_link: bool) -> Result<OwnedFd, SandboxError> {
    let entry = protect_ns::open_entry(path, is_link)?;
    // SAFETY: an all-zero `stat` is valid and the kernel fills it in.
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: `entry` is open and `stat` is writable.
    check(unsafe { libc::fstat(entry.as_raw_fd(), &mut stat) })
        .map_err(|err| failed("inspect", path, &err))?;
    let planned = (plan.hidden.iter()).any(|hidden| {
        hidden.path == path && (hidden.dev, hidden.ino) == (stat.st_dev, stat.st_ino)
    });
    if !planned {
        return Err(failed("hide", path, &io::Error::other("it was replaced")));
    }
    Ok(entry)
}

/// A small, empty, detached tmpfs.
fn new_tmpfs() -> io::Result<OwnedFd> {
    const FSOPEN_CLOEXEC: libc::c_long = 1;
    const FSCONFIG_SET_STRING: libc::c_long = 1;
    const FSCONFIG_CMD_CREATE: libc::c_long = 6;
    const FSMOUNT_CLOEXEC: libc::c_long = 1;

    let owned = |fd: libc::c_long| -> io::Result<OwnedFd> {
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a new descriptor that nothing else owns.
        Ok(unsafe { OwnedFd::from_raw_fd(fd as RawFd) })
    };
    // SAFETY: the name is a constant NUL-terminated string.
    let context =
        owned(unsafe { libc::syscall(libc::SYS_fsopen, c"tmpfs".as_ptr(), FSOPEN_CLOEXEC) })?;
    let configure = |command: libc::c_long, key: Option<&CStr>, value: Option<&CStr>| {
        let pointer = |text: Option<&CStr>| text.map_or(std::ptr::null(), CStr::as_ptr);
        // SAFETY: `context` is open and both strings are NUL-terminated or null, as the command wants.
        let rc = unsafe {
            libc::syscall(
                libc::SYS_fsconfig,
                context.as_raw_fd(),
                command,
                pointer(key),
                pointer(value),
                0,
            )
        };
        check(rc as libc::c_int)
    };
    configure(FSCONFIG_SET_STRING, Some(c"mode"), Some(c"0755"))?;
    configure(FSCONFIG_SET_STRING, Some(c"size"), Some(c"1m"))?;
    configure(FSCONFIG_CMD_CREATE, None, None)?;
    let attributes = libc::MOUNT_ATTR_NOSUID | libc::MOUNT_ATTR_NODEV | libc::MOUNT_ATTR_NOEXEC;
    // SAFETY: `context` is open; the other arguments are integers.
    owned(unsafe {
        libc::syscall(
            libc::SYS_fsmount,
            context.as_raw_fd(),
            FSMOUNT_CLOEXEC,
            attributes,
        )
    })
}

/// Look at every hidden path the way the program will. Finding the original file again means a mount did not
/// do what the plan says, or that something changed since.
fn verify(plan: &FencePlan) -> Result<(), FenceRefusal> {
    for hidden in &plan.hidden {
        match hidden.path.symlink_metadata() {
            Ok(meta) if (meta.dev(), meta.ino()) == (hidden.dev, hidden.ino) => {
                return Err(FenceRefusal::unsupported(format!(
                    "{:?} is still visible behind the fence",
                    hidden.path
                )));
            }
            _ => {}
        }
    }
    Ok(())
}

/// Whether exec will find `program`, as execvp looks for it.
pub(super) fn can_start(program: &OsStr, path: Option<&OsStr>) -> bool {
    let executable = |candidate: PathBuf| {
        CString::new(candidate.as_os_str().as_bytes()).is_ok_and(|name| {
            // SAFETY: `name` is NUL-terminated.
            candidate.is_file() && unsafe { libc::access(name.as_ptr(), libc::X_OK) } == 0
        })
    };
    if program.as_bytes().contains(&b'/') {
        return executable(PathBuf::from(program));
    }
    let path = path.unwrap_or(OsStr::new("/bin:/usr/bin"));
    path.as_bytes()
        .split(|byte| *byte == b':')
        .any(|dir| executable(Path::new(OsStr::from_bytes(dir)).join(program)))
}

#[repr(C)]
struct RulesetAttr {
    handled_access_fs: u64,
    handled_access_net: u64,
    scoped: u64,
}

#[repr(C)]
struct NetPortAttr {
    allowed_access: u64,
    port: u64,
}

/// The two layers that need no namespace, made ready so that applying them only makes plain syscalls.
pub(super) struct KernelLayers {
    ruleset: OwnedFd,
    filter: Vec<libc::sock_filter>,
}

impl KernelLayers {
    pub(super) fn prepare(denied_ports: &[u16]) -> Result<Self, FenceRefusal> {
        #[cfg(target_arch = "x86_64")]
        let arch = Some(SeccompArch::X86_64);
        #[cfg(target_arch = "aarch64")]
        let arch = Some(SeccompArch::Aarch64);
        #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
        let arch: Option<SeccompArch> = None;
        let Some(arch) = arch else {
            return Err(FenceRefusal::unsupported("no syscall filter for this CPU"));
        };
        let filter = build_vault_fence_seccomp(arch)
            .instructions
            .iter()
            .map(|ins| libc::sock_filter {
                code: ins.code,
                jt: ins.jt,
                jf: ins.jf,
                k: ins.k,
            })
            .collect();
        Ok(Self {
            ruleset: landlock_ruleset(landlock_abi(), denied_ports)?,
            filter,
        })
    }

    /// Enter the Landlock domain. Any domain also refuses to look into processes outside it. Needs
    /// CAP_SYS_ADMIN in the user namespace or no_new_privs.
    pub(super) fn restrict_processes_and_ports(&self) -> io::Result<()> {
        // SAFETY: `ruleset` is an open Landlock ruleset.
        let rc = unsafe {
            libc::syscall(
                libc::SYS_landlock_restrict_self,
                self.ruleset.as_raw_fd(),
                0u32,
            )
        };
        check(rc as libc::c_int)
    }

    /// Needs no_new_privs.
    pub(super) fn install_filter(&mut self) -> io::Result<()> {
        let program = libc::sock_fprog {
            len: u16::try_from(self.filter.len())
                .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?,
            filter: self.filter.as_mut_ptr(),
        };
        // SAFETY: `program` points at `len` instructions that outlive the call. The kernel copies them.
        check(unsafe { libc::prctl(libc::PR_SET_SECCOMP, libc::SECCOMP_MODE_FILTER, &program) })
    }
}

/// The kernel's Landlock version. 0 without Landlock.
pub(super) fn landlock_abi() -> i64 {
    const VERSION: u32 = 1;
    // SAFETY: with this flag the kernel takes a null pointer and size 0.
    let abi = unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            std::ptr::null::<RulesetAttr>(),
            0usize,
            VERSION,
        )
    };
    abi.max(0)
}

/// Whether the fence closes abstract sockets on this kernel.
pub(crate) fn scopes_abstract_sockets() -> bool {
    landlock_abi() >= ABSTRACT_SOCKET_LANDLOCK_ABI
}

/// Rules for connecting to every TCP port but `denied_ports`.
pub(super) fn landlock_ruleset(abi: i64, denied_ports: &[u16]) -> Result<OwnedFd, FenceRefusal> {
    const RULE_NET_PORT: u32 = 2;
    if abi < MIN_FENCE_LANDLOCK_ABI {
        return Err(FenceRefusal::new(
            FenceUnavailable::KernelTooOld,
            format!("Landlock version {abi}, but {MIN_FENCE_LANDLOCK_ABI} is needed"),
        ));
    }
    let failed =
        |what: &str| FenceRefusal::unsupported(format!("{what}: {}", io::Error::last_os_error()));
    let scopes = abi >= ABSTRACT_SOCKET_LANDLOCK_ABI;
    let attr = RulesetAttr {
        handled_access_fs: 0,
        handled_access_net: LANDLOCK_ACCESS_NET_CONNECT_TCP,
        scoped: if scopes {
            LANDLOCK_SCOPE_ABSTRACT_UNIX_SOCKET
        } else {
            0
        },
    };
    // Older kernels refuse a structure with a field they do not know.
    let size = if scopes {
        std::mem::size_of::<RulesetAttr>()
    } else {
        std::mem::offset_of!(RulesetAttr, scoped)
    };
    // SAFETY: `attr` is readable for `size` bytes.
    let fd = unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            &attr as *const RulesetAttr,
            size,
            0u32,
        )
    };
    if fd < 0 {
        return Err(failed("Landlock ruleset"));
    }
    // SAFETY: a new descriptor this function owns.
    let ruleset = unsafe { OwnedFd::from_raw_fd(fd as RawFd) };
    for port in (0..=u16::MAX).filter(|port| !denied_ports.contains(port)) {
        let rule = NetPortAttr {
            allowed_access: LANDLOCK_ACCESS_NET_CONNECT_TCP,
            port: u64::from(port),
        };
        // SAFETY: `ruleset` is open and `rule` is a complete structure for this rule type.
        let rc = unsafe {
            libc::syscall(
                libc::SYS_landlock_add_rule,
                ruleset.as_raw_fd(),
                RULE_NET_PORT,
                &rule as *const NetPortAttr,
                0u32,
            )
        };
        if rc != 0 {
            return Err(failed("Landlock port rule"));
        }
    }
    Ok(ruleset)
}
